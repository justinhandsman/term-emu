mod calendar_view;
mod canvas_view;
pub mod runtime;
mod triggers_view;

pub use runtime::AutomationRuntime;

use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, popover_shadows, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, div,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use term_core::{
    AutomationWorkflow, AutomationsStore, CalendarViewMode, CivilDate, CivilDateTime,
    CronSchedule, EdgeCondition, EventSource, RunMode, RunStatus, RunTriggerKind, StepRunStatus,
    TriggerSpec, WorkflowEdge, WorkflowNode, WorkflowNodeKind, WorkflowRun, WorkflowTemplateKind,
    auto_layout_workflow, automations_now_ms, create_workflow_from_template, describe_cron_human,
    local_tz_offset_secs, sample_event_for_source, sample_webhook_payload, would_create_cycle,
};
use uuid::Uuid;

pub const NODE_CARD_W: f32 = 198.0;
pub const NODE_CARD_H: f32 = 94.0;

#[derive(Debug, Clone)]
pub enum AutomationsPaneEvent {
    Focused(term_core::PaneId),
    Close,
    OpenOmpSession {
        session_id: String,
        cwd: PathBuf,
    },
    Toast(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutomationsTab {
    #[default]
    Canvas,
    Calendar,
    Triggers,
}

impl AutomationsTab {
    pub const ALL: &[Self] = &[Self::Canvas, Self::Calendar, Self::Triggers];

    pub fn label(self) -> &'static str {
        match self {
            Self::Canvas => "Workflow Canvas",
            Self::Calendar => "Run Calendar",
            Self::Triggers => "Triggers & Events",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Canvas => IconName::Workflow,
            Self::Calendar => IconName::CalendarDays,
            Self::Triggers => IconName::Webhook,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarFilter {
    #[default]
    All,
    Schedule,
    Events,
}

impl SidebarFilter {
    pub const ALL: &[Self] = &[Self::All, Self::Schedule, Self::Events];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Schedule => "Schedule",
            Self::Events => "Events",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CanvasSelection {
    #[default]
    None,
    Node(String),
    Edge(String),
}

#[derive(Debug, Clone)]
pub(super) struct NodeDragState {
    pub node_id: String,
    pub start_mouse_x: f32,
    pub start_mouse_y: f32,
    pub orig_x: f32,
    pub orig_y: f32,
    pub moved: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PanDragState {
    pub start_mouse_x: f32,
    pub start_mouse_y: f32,
    pub orig_pan_x: f32,
    pub orig_pan_y: f32,
}

#[derive(Debug, Clone)]
pub(super) struct WiringState {
    pub from_node: String,
    pub condition: EdgeCondition,
}

pub struct AutomationsPaneView {
    pub pane_id: term_core::PaneId,
    focus_handle: FocusHandle,
    pub runtime: Arc<AutomationRuntime>,
    pub snapshot: AutomationsStore,
    last_revision: u64,
    pub active_tab: AutomationsTab,
    pub sidebar_filter: SidebarFilter,
    pub selected_workflow_id: Option<Uuid>,
    pub template_menu_open: bool,
    pub confirm_delete_id: Option<Uuid>,

    // Canvas interaction & run playback state
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
    pub selection: CanvasSelection,
    pub canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) dragging_node: Option<NodeDragState>,
    pub(super) panning: Option<PanDragState>,
    pub(super) wiring: Option<WiringState>,
    pub(super) pointer_canvas: Option<(f32, f32)>,
    pub sim_fail_branch: bool,
    pub active_run_id: Option<Uuid>,
    pub selected_step_node_id: Option<String>,
    pub run_drawer_open: bool,
    pub anim_epoch: Instant,

    // Calendar state (Day / Week / Month)
    pub cal_mode: CalendarViewMode,
    pub cal_anchor: CivilDate,
    pub cal_source_filter: Option<RunTriggerKind>,
    pub cal_show_upcoming: bool,
    pub cal_show_simulations: bool,
    pub cal_selected_run_id: Option<Uuid>,
    pub cal_selected_upcoming: Option<(Uuid, u64)>,

    // Triggers & Event Simulator state
    pub sim_event_source: EventSource,
    pub expanded_event_id: Option<Uuid>,
    pub copied_key: Option<(&'static str, Instant)>,

    // Inspector & form InputState / TextareaState entities
    syncing_inputs: bool,
    pub wf_name_input: Entity<InputState>,
    pub wf_desc_input: Entity<InputState>,
    pub wf_cwd_input: Entity<InputState>,
    pub node_label_input: Entity<InputState>,
    pub cron_input: Entity<InputState>,
    pub filter_repo_input: Entity<InputState>,
    pub filter_branch_input: Entity<InputState>,
    pub filter_text_input: Entity<InputState>,
    pub agent_prompt_input: Entity<TextareaState>,
    pub agent_model_input: Entity<InputState>,
    pub agent_tools_input: Entity<InputState>,
    pub agent_cost_input: Entity<InputState>,
    pub agent_timeout_input: Entity<InputState>,
    pub test_cmd_input: Entity<InputState>,
    pub test_subdir_input: Entity<InputState>,
    pub test_timeout_input: Entity<InputState>,
    pub git_branch_input: Entity<InputState>,
    pub git_commit_input: Entity<InputState>,
    pub git_pr_title_input: Entity<InputState>,
    pub git_pr_body_input: Entity<TextareaState>,
    pub git_custom_input: Entity<InputState>,
    pub cond_pattern_input: Entity<InputState>,
    pub notify_title_input: Entity<InputState>,
    pub notify_body_input: Entity<TextareaState>,
    pub webhook_port_input: Entity<InputState>,
    pub secret_github_input: Entity<InputState>,
    pub secret_slack_input: Entity<InputState>,
    pub secret_linear_input: Entity<InputState>,
    pub secret_sentry_input: Entity<InputState>,
    pub custom_event_json_input: Entity<TextareaState>,

    _subs: Vec<Subscription>,
    _poll_task: Task<()>,
}

impl EventEmitter<AutomationsPaneEvent> for AutomationsPaneView {}

impl Focusable for AutomationsPaneView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AutomationsPaneView {
    pub fn new(
        pane_id: term_core::PaneId,
        cwd: PathBuf,
        runtime: Arc<AutomationRuntime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = runtime.snapshot();
        let last_revision = runtime.revision();
        let selected_workflow_id = snapshot.workflows.first().map(|w| w.id);
        let today = CivilDateTime::from_unix_ms(automations_now_ms(), local_tz_offset_secs()).date;

        let mk_input = |ph: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let mk_textarea =
            |ph: &'static str, min_r: usize, max_r: usize, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut st = TextareaState::new(window, cx)
                        .placeholder(ph)
                        .soft_wrap(true);
                    st.set_auto_grow(min_r, max_r, cx);
                    st
                })
            };

        let wf_name_input = mk_input("Workflow name", window, cx);
        let wf_desc_input = mk_input("Short description…", window, cx);
        let cwd_placeholder = format!("Default: {}", cwd.display());
        let wf_cwd_input = cx.new(|cx| InputState::new(window, cx).placeholder(cwd_placeholder));
        let node_label_input = mk_input("Step label", window, cx);
        let cron_input = mk_input("0 9 * * 1-5", window, cx);
        let filter_repo_input = mk_input("Any repo / channel / team / project", window, cx);
        let filter_branch_input = mk_input("Any branch / label / severity", window, cx);
        let filter_text_input = mk_input("Optional keyword match", window, cx);
        let agent_prompt_input = mk_textarea("Instructions for OMP Agent…", 4, 10, window, cx);
        let agent_model_input = mk_input("Default OMP model", window, cx);
        let agent_tools_input = mk_input("Optional comma-separated tools", window, cx);
        let agent_cost_input = mk_input("e.g. 1.00", window, cx);
        let agent_timeout_input = mk_input("600", window, cx);
        let test_cmd_input = mk_input("cargo test --workspace", window, cx);
        let test_subdir_input = mk_input("Optional relative subdir", window, cx);
        let test_timeout_input = mk_input("300", window, cx);
        let git_branch_input = mk_input("fix/auto-branch", window, cx);
        let git_commit_input = mk_input("chore: automated change", window, cx);
        let git_pr_title_input = mk_input("PR title (supports {{event.title}})", window, cx);
        let git_pr_body_input = mk_textarea("PR description…", 3, 6, window, cx);
        let git_custom_input = mk_input("status --short", window, cx);
        let cond_pattern_input = mk_input("Substring or regex pattern", window, cx);
        let notify_title_input = mk_input("Notification title", window, cx);
        let notify_body_input = mk_textarea("Notification body…", 2, 5, window, cx);
        let webhook_port_input = mk_input("18765", window, cx);
        let secret_github_input = mk_input("Optional X-Hub-Signature-256 secret", window, cx);
        let secret_slack_input = mk_input("Optional Slack signing secret", window, cx);
        let secret_linear_input = mk_input("Optional Linear webhook secret", window, cx);
        let secret_sentry_input = mk_input("Optional Sentry client secret", window, cx);
        let custom_event_json_input = mk_textarea("Webhook JSON payload…", 6, 12, window, cx);

        let mut subs = Vec::new();
        macro_rules! bind_input {
            ($ent:expr, $handler:expr) => {
                subs.push(cx.subscribe(&$ent, |this, ent, ev: &InputEvent, cx| {
                    if this.syncing_inputs || !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    let val = ent.read(cx).value().to_string();
                    $handler(this, val, cx);
                }));
            };
        }

        bind_input!(wf_name_input, |this: &mut Self, val: String, cx| {
            this.mutate_active_workflow(|wf| wf.name = val, cx);
        });
        bind_input!(wf_desc_input, |this: &mut Self, val: String, cx| {
            this.mutate_active_workflow(|wf| wf.description = val, cx);
        });
        bind_input!(wf_cwd_input, |this: &mut Self, val: String, cx| {
            this.mutate_active_workflow(|wf| wf.cwd = val, cx);
        });
        bind_input!(node_label_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(|n| n.label = val, cx);
        });
        bind_input!(cron_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Schedule(spec),
                    } = &mut n.kind
                    {
                        spec.cron = val;
                    }
                },
                cx,
            );
        });
        bind_input!(filter_repo_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(f),
                    } = &mut n.kind
                    {
                        f.repo_or_project = val;
                    }
                },
                cx,
            );
        });
        bind_input!(filter_branch_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(f),
                    } = &mut n.kind
                    {
                        f.branch_or_label = val;
                    }
                },
                cx,
            );
        });
        bind_input!(filter_text_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(f),
                    } = &mut n.kind
                    {
                        f.text_contains = val;
                    }
                },
                cx,
            );
        });
        bind_input!(agent_prompt_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Agent { prompt, .. } = &mut n.kind {
                        *prompt = val;
                    }
                },
                cx,
            );
        });
        bind_input!(agent_model_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Agent { model, .. } = &mut n.kind {
                        *model = val;
                    }
                },
                cx,
            );
        });
        bind_input!(agent_tools_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Agent { tools, .. } = &mut n.kind {
                        *tools = val;
                    }
                },
                cx,
            );
        });
        bind_input!(agent_cost_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Agent { max_cost_usd, .. } = &mut n.kind {
                        *max_cost_usd = val.trim().parse::<f64>().ok().filter(|v| *v > 0.0);
                    }
                },
                cx,
            );
        });
        bind_input!(agent_timeout_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Agent { timeout_secs, .. } = &mut n.kind
                        && let Ok(secs) = val.trim().parse::<u64>()
                    {
                        *timeout_secs = secs.clamp(10, 7200);
                    }
                },
                cx,
            );
        });
        bind_input!(test_cmd_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Tests { command, .. } = &mut n.kind {
                        *command = val;
                    }
                },
                cx,
            );
        });
        bind_input!(test_subdir_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Tests { subdir, .. } = &mut n.kind {
                        *subdir = val;
                    }
                },
                cx,
            );
        });
        bind_input!(test_timeout_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Tests { timeout_secs, .. } = &mut n.kind
                        && let Ok(secs) = val.trim().parse::<u64>()
                    {
                        *timeout_secs = secs.clamp(5, 3600);
                    }
                },
                cx,
            );
        });
        bind_input!(git_branch_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Git { branch, .. } = &mut n.kind {
                        *branch = val;
                    }
                },
                cx,
            );
        });
        bind_input!(git_commit_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Git { commit_message, .. } = &mut n.kind {
                        *commit_message = val;
                    }
                },
                cx,
            );
        });
        bind_input!(git_pr_title_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Git { pr_title, .. } = &mut n.kind {
                        *pr_title = val;
                    }
                },
                cx,
            );
        });
        bind_input!(git_pr_body_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Git { pr_body, .. } = &mut n.kind {
                        *pr_body = val;
                    }
                },
                cx,
            );
        });
        bind_input!(git_custom_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Git { custom_args, .. } = &mut n.kind {
                        *custom_args = val;
                    }
                },
                cx,
            );
        });
        bind_input!(cond_pattern_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Condition { pattern, .. } = &mut n.kind {
                        *pattern = val;
                    }
                },
                cx,
            );
        });
        bind_input!(notify_title_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Notify { title, .. } = &mut n.kind {
                        *title = val;
                    }
                },
                cx,
            );
        });
        bind_input!(notify_body_input, |this: &mut Self, val: String, cx| {
            this.mutate_selected_node(
                |n| {
                    if let WorkflowNodeKind::Notify { body, .. } = &mut n.kind {
                        *body = val;
                    }
                },
                cx,
            );
        });

        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let fast = this
                    .read_with(cx, |v, _| v.runtime.active_run_count() > 0)
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(Duration::from_millis(if fast { 90 } else { 420 }))
                    .await;
                let res = this.update(cx, |v, cx| {
                    let rev = v.runtime.revision();
                    if rev != v.last_revision {
                        v.snapshot = v.runtime.snapshot();
                        v.last_revision = rev;
                        if let Some(sel) = v.selected_workflow_id
                            && !v.snapshot.workflows.iter().any(|w| w.id == sel)
                        {
                            v.selected_workflow_id = v.snapshot.workflows.first().map(|w| w.id);
                        }
                        cx.notify();
                    } else if fast {
                        // Drive smooth edge flow pulse while running/simulating.
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        });

        let mut view = Self {
            pane_id,
            focus_handle: cx.focus_handle(),
            runtime,
            snapshot,
            last_revision,
            active_tab: AutomationsTab::Canvas,
            sidebar_filter: SidebarFilter::All,
            selected_workflow_id,
            template_menu_open: false,
            confirm_delete_id: None,
            pan_x: 24.0,
            pan_y: 20.0,
            zoom: 1.0,
            selection: CanvasSelection::None,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            dragging_node: None,
            panning: None,
            wiring: None,
            pointer_canvas: None,
            sim_fail_branch: false,
            active_run_id: None,
            selected_step_node_id: None,
            run_drawer_open: false,
            anim_epoch: Instant::now(),
            cal_mode: CalendarViewMode::Month,
            cal_anchor: today,
            cal_source_filter: None,
            cal_show_upcoming: true,
            cal_show_simulations: true,
            cal_selected_run_id: None,
            cal_selected_upcoming: None,
            sim_event_source: EventSource::GitHub,
            expanded_event_id: None,
            copied_key: None,
            syncing_inputs: false,
            wf_name_input,
            wf_desc_input,
            wf_cwd_input,
            node_label_input,
            cron_input,
            filter_repo_input,
            filter_branch_input,
            filter_text_input,
            agent_prompt_input,
            agent_model_input,
            agent_tools_input,
            agent_cost_input,
            agent_timeout_input,
            test_cmd_input,
            test_subdir_input,
            test_timeout_input,
            git_branch_input,
            git_commit_input,
            git_pr_title_input,
            git_pr_body_input,
            git_custom_input,
            cond_pattern_input,
            notify_title_input,
            notify_body_input,
            webhook_port_input,
            secret_github_input,
            secret_slack_input,
            secret_linear_input,
            secret_sentry_input,
            custom_event_json_input,
            _subs: subs,
            _poll_task: poll_task,
        };
        view.sync_webhook_inputs(window, cx);
        view.sync_custom_event_sample(EventSource::GitHub, window, cx);
        view.sync_inspector_inputs(window, cx);
        view.apply_initial_canvas_framing();
        view
    }

    pub fn apply_initial_canvas_framing(&mut self) {
        let Some(wf) = self.active_workflow() else {
            self.zoom = 1.0;
            self.pan_x = 24.0;
            self.pan_y = 20.0;
            return;
        };
        if wf.nodes.is_empty() {
            self.zoom = 1.0;
            self.pan_x = 24.0;
            self.pan_y = 20.0;
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for n in &wf.nodes {
            min_x = min_x.min(n.x);
            min_y = min_y.min(n.y);
            max_x = max_x.max(n.x + NODE_CARD_W);
            max_y = max_y.max(n.y + NODE_CARD_H);
        }
        let bounds = self.canvas_bounds.get();
        let bw = f32::from(bounds.size.width);
        let bh = f32::from(bounds.size.height);
        // Before first paint, assume a comfortable 760×480 canvas area so the whole DAG fits immediately.
        let view_w = if bw > 200.0 { bw } else { 760.0 };
        let view_h = if bh > 160.0 { bh } else { 480.0 };
        let content_w = (max_x - min_x).max(200.0);
        let content_h = (max_y - min_y).max(120.0);
        let z = ((view_w - 56.0) / content_w)
            .min((view_h - 64.0) / content_h)
            .clamp(0.62, 1.0);
        self.zoom = z;
        self.pan_x = ((view_w - content_w * z) * 0.5 - min_x * z).max(18.0);
        self.pan_y = ((view_h - content_h * z) * 0.42 - min_y * z).max(24.0);
    }

    pub fn active_workflow(&self) -> Option<&AutomationWorkflow> {
        let id = self.selected_workflow_id?;
        self.snapshot.workflows.iter().find(|w| w.id == id)
    }

    pub fn active_run(&self) -> Option<&WorkflowRun> {
        if let Some(rid) = self.active_run_id
            && let Some(r) = self.snapshot.runs.iter().find(|r| r.id == rid)
        {
            return Some(r);
        }
        let wf_id = self.selected_workflow_id?;
        self.snapshot.runs.iter().find(|r| r.workflow_id == wf_id)
    }

    pub fn select_workflow(&mut self, wf_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_workflow_id = Some(wf_id);
        self.selection = CanvasSelection::None;
        self.wiring = None;
        self.dragging_node = None;
        self.confirm_delete_id = None;
        self.active_run_id = self
            .snapshot
            .runs
            .iter()
            .find(|r| r.workflow_id == wf_id)
            .map(|r| r.id);
        self.selected_step_node_id = None;
        self.sync_inspector_inputs(window, cx);
        self.apply_initial_canvas_framing();
        cx.notify();
    }

    pub fn select_node(&mut self, node_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = CanvasSelection::Node(node_id.clone());
        self.selected_step_node_id = Some(node_id);
        self.sync_inspector_inputs(window, cx);
        cx.notify();
    }

    pub fn select_edge(&mut self, edge_id: String, cx: &mut Context<Self>) {
        self.selection = CanvasSelection::Edge(edge_id);
        cx.notify();
    }

    pub fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = CanvasSelection::None;
        self.wiring = None;
        self.sync_inspector_inputs(window, cx);
        cx.notify();
    }

    pub fn mutate_active_workflow(
        &mut self,
        f: impl FnOnce(&mut AutomationWorkflow),
        cx: &mut Context<Self>,
    ) {
        let Some(wf_id) = self.selected_workflow_id else {
            return;
        };
        let now = automations_now_ms();
        self.runtime.mutate_store(|st| {
            if let Some(wf) = st.workflows.iter_mut().find(|w| w.id == wf_id) {
                f(wf);
                wf.updated_at_ms = now;
            }
        });
        self.snapshot = self.runtime.snapshot();
        self.last_revision = self.runtime.revision();
        cx.notify();
    }

    pub fn mutate_selected_node(
        &mut self,
        f: impl FnOnce(&mut WorkflowNode),
        cx: &mut Context<Self>,
    ) {
        let CanvasSelection::Node(node_id) = &self.selection else {
            return;
        };
        let node_id = node_id.clone();
        self.mutate_active_workflow(
            |wf| {
                if let Some(n) = wf.node_by_id_mut(&node_id) {
                    f(n);
                }
            },
            cx,
        );
    }

    pub fn add_workflow_from_template(
        &mut self,
        kind: WorkflowTemplateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wf = create_workflow_from_template(kind);
        let id = wf.id;
        self.runtime.mutate_store(|st| {
            st.workflows.insert(0, wf);
        });
        self.snapshot = self.runtime.snapshot();
        self.last_revision = self.runtime.revision();
        self.template_menu_open = false;
        self.active_tab = AutomationsTab::Canvas;
        self.select_workflow(id, window, cx);
        cx.emit(AutomationsPaneEvent::Toast(format!("Created {}", kind.label())));
    }

    pub fn duplicate_active_workflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut copy) = self.active_workflow().cloned() else {
            return;
        };
        let now = automations_now_ms();
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (Copy)", copy.name);
        copy.enabled = false;
        copy.created_at_ms = now;
        copy.updated_at_ms = now;
        copy.last_scheduled_minute = None;
        let new_id = copy.id;
        self.runtime.mutate_store(|st| st.workflows.insert(0, copy));
        self.snapshot = self.runtime.snapshot();
        self.last_revision = self.runtime.revision();
        self.select_workflow(new_id, window, cx);
    }

    pub fn delete_workflow(&mut self, wf_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.runtime.mutate_store(|st| {
            st.workflows.retain(|w| w.id != wf_id);
        });
        self.snapshot = self.runtime.snapshot();
        self.last_revision = self.runtime.revision();
        self.confirm_delete_id = None;
        if self.selected_workflow_id == Some(wf_id) {
            self.selected_workflow_id = self.snapshot.workflows.first().map(|w| w.id);
            self.selection = CanvasSelection::None;
            self.sync_inspector_inputs(window, cx);
        }
        cx.notify();
    }

    pub fn add_step_node(
        &mut self,
        prefix: &str,
        label: &str,
        kind: WorkflowNodeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(wf_id) = self.selected_workflow_id else {
            return;
        };
        let anchor_id = match &self.selection {
            CanvasSelection::Node(id) => Some(id.clone()),
            _ => self
                .active_workflow()
                .and_then(|w| w.nodes.last().map(|n| n.id.clone())),
        };

        let mut created_id = String::new();
        self.runtime.mutate_store(|st| {
            if let Some(wf) = st.workflows.iter_mut().find(|w| w.id == wf_id) {
                let id = wf.next_node_id(prefix);
                let (x, y) = if let Some(aid) = &anchor_id
                    && let Some(a) = wf.node_by_id(aid)
                {
                    (a.x + 288.0, a.y)
                } else {
                    (352.0, 200.0)
                };
                wf.nodes.push(WorkflowNode {
                    id: id.clone(),
                    label: label.to_string(),
                    x,
                    y,
                    kind,
                });
                if let Some(aid) = anchor_id {
                    let eid = wf.next_edge_id();
                    wf.edges.push(WorkflowEdge {
                        id: eid,
                        from: aid,
                        to: id.clone(),
                        condition: EdgeCondition::Always,
                        label: String::new(),
                    });
                }
                wf.updated_at_ms = automations_now_ms();
                created_id = id;
            }
        });
        self.snapshot = self.runtime.snapshot();
        self.last_revision = self.runtime.revision();
        if !created_id.is_empty() {
            self.select_node(created_id, window, cx);
        }
    }

    pub fn connect_nodes(
        &mut self,
        from: String,
        to: String,
        condition: EdgeCondition,
        cx: &mut Context<Self>,
    ) {
        let Some(wf) = self.active_workflow() else {
            return;
        };
        if from == to {
            return;
        }
        if wf.edges.iter().any(|e| e.from == from && e.to == to) {
            cx.emit(AutomationsPaneEvent::Toast(
                "Those two steps are already connected.".to_string(),
            ));
            return;
        }
        if would_create_cycle(wf, &from, &to) {
            cx.emit(AutomationsPaneEvent::Toast(
                "Cannot connect: would create a cycle in the workflow.".to_string(),
            ));
            return;
        }
        self.mutate_active_workflow(
            |wf| {
                let eid = wf.next_edge_id();
                wf.edges.push(WorkflowEdge {
                    id: eid,
                    from,
                    to,
                    condition,
                    label: String::new(),
                });
            },
            cx,
        );
    }

    pub fn delete_node(&mut self, node_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Protect the primary Trigger node from deletion.
        let is_trigger = self
            .active_workflow()
            .and_then(|w| w.node_by_id(node_id))
            .is_some_and(|n| matches!(n.kind, WorkflowNodeKind::Trigger { .. }));
        if is_trigger {
            cx.emit(AutomationsPaneEvent::Toast(
                "The Trigger entry node cannot be deleted; edit its trigger type instead."
                    .to_string(),
            ));
            return;
        }
        let target = node_id.to_string();
        self.mutate_active_workflow(
            |wf| {
                wf.nodes.retain(|n| n.id != target);
                wf.edges.retain(|e| e.from != target && e.to != target);
            },
            cx,
        );
        self.clear_selection(window, cx);
    }

    pub fn delete_edge(&mut self, edge_id: &str, cx: &mut Context<Self>) {
        let target = edge_id.to_string();
        self.mutate_active_workflow(
            |wf| {
                wf.edges.retain(|e| e.id != target);
            },
            cx,
        );
        if self.selection == CanvasSelection::Edge(target) {
            self.selection = CanvasSelection::None;
        }
        cx.notify();
    }

    pub fn cycle_edge_condition(&mut self, edge_id: &str, cx: &mut Context<Self>) {
        let target = edge_id.to_string();
        self.mutate_active_workflow(
            |wf| {
                if let Some(e) = wf.edges.iter_mut().find(|e| e.id == target) {
                    e.condition = e.condition.next();
                }
            },
            cx,
        );
    }

    pub fn set_edge_condition(
        &mut self,
        edge_id: &str,
        cond: EdgeCondition,
        cx: &mut Context<Self>,
    ) {
        let target = edge_id.to_string();
        self.mutate_active_workflow(
            |wf| {
                if let Some(e) = wf.edges.iter_mut().find(|e| e.id == target) {
                    e.condition = cond;
                }
            },
            cx,
        );
    }

    pub fn auto_layout_active(&mut self, cx: &mut Context<Self>) {
        self.mutate_active_workflow(auto_layout_workflow, cx);
        self.pan_x = 24.0;
        self.pan_y = 20.0;
        self.zoom = 1.0;
        cx.notify();
    }

    pub fn fit_canvas(&mut self, cx: &mut Context<Self>) {
        let Some(wf) = self.active_workflow() else {
            return;
        };
        if wf.nodes.is_empty() {
            self.pan_x = 24.0;
            self.pan_y = 20.0;
            self.zoom = 1.0;
            cx.notify();
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for n in &wf.nodes {
            min_x = min_x.min(n.x);
            min_y = min_y.min(n.y);
            max_x = max_x.max(n.x + NODE_CARD_W);
            max_y = max_y.max(n.y + NODE_CARD_H);
        }
        let bounds = self.canvas_bounds.get();
        let bw = f32::from(bounds.size.width).max(600.0);
        let bh = f32::from(bounds.size.height).max(360.0);
        let content_w = (max_x - min_x).max(200.0);
        let content_h = (max_y - min_y).max(120.0);
        let z = ((bw - 80.0) / content_w)
            .min((bh - 80.0) / content_h)
            .clamp(0.55, 1.15);
        self.zoom = z;
        self.pan_x = (bw - content_w * z) * 0.5 - min_x * z;
        self.pan_y = (bh - content_h * z) * 0.5 - min_y * z;
        cx.notify();
    }

    pub fn start_simulation(&mut self, cx: &mut Context<Self>) {
        let Some(wf) = self.active_workflow().cloned() else {
            return;
        };
        let (trigger, event, detail) = match wf.trigger_spec() {
            TriggerSpec::Event(f) => {
                let sample = sample_event_for_source(f.source);
                let d = format!(
                    "Simulated {} · {}{}",
                    f.source.label(),
                    sample.event_type,
                    if self.sim_fail_branch {
                        " (fail path)"
                    } else {
                        ""
                    }
                );
                (RunTriggerKind::Event(f.source), Some(sample), d)
            }
            TriggerSpec::Schedule(s) => (
                RunTriggerKind::Schedule,
                None,
                format!(
                    "Simulated schedule ({}){}",
                    describe_cron_human(&s.cron),
                    if self.sim_fail_branch {
                        " · fail path"
                    } else {
                        ""
                    }
                ),
            ),
            TriggerSpec::Manual => (
                RunTriggerKind::Manual,
                None,
                if self.sim_fail_branch {
                    "Manual simulation (fail path)".to_string()
                } else {
                    "Manual dry-run simulation".to_string()
                },
            ),
        };
        if let Some(rid) = self.runtime.launch_workflow_run(
            wf.id,
            RunMode::Simulation,
            trigger,
            detail,
            event,
            self.sim_fail_branch,
        ) {
            self.active_run_id = Some(rid);
            self.run_drawer_open = true;
            self.snapshot = self.runtime.snapshot();
            self.last_revision = self.runtime.revision();
            cx.notify();
        }
    }

    pub fn start_live_run(&mut self, cx: &mut Context<Self>) {
        let Some(wf) = self.active_workflow().cloned() else {
            return;
        };
        let (trigger, event, detail) = match wf.trigger_spec() {
            TriggerSpec::Event(f) => {
                // Use latest received event for this source if available, else sample context for manual trigger.
                let latest = self
                    .snapshot
                    .event_logs
                    .iter()
                    .find(|e| e.source == f.source)
                    .cloned();
                let d = latest
                    .as_ref()
                    .map(|e| format!("Live run ({} · {})", e.source.label(), e.title))
                    .unwrap_or_else(|| format!("Manual live run ({})", f.source.label()));
                (RunTriggerKind::Event(f.source), latest, d)
            }
            TriggerSpec::Schedule(_) => (
                RunTriggerKind::Schedule,
                None,
                "Manual live run of scheduled workflow".to_string(),
            ),
            TriggerSpec::Manual => (RunTriggerKind::Manual, None, "Manual live run".to_string()),
        };
        if let Some(rid) =
            self.runtime
                .launch_workflow_run(wf.id, RunMode::Live, trigger, detail, event, false)
        {
            self.active_run_id = Some(rid);
            self.run_drawer_open = true;
            self.snapshot = self.runtime.snapshot();
            self.last_revision = self.runtime.revision();
            cx.notify();
        }
    }

    pub fn stop_active_run(&mut self, cx: &mut Context<Self>) {
        if let Some(wf_id) = self.selected_workflow_id
            && let Some(rid) = self.runtime.active_run_for_workflow(wf_id)
        {
            self.runtime.cancel_run(rid);
            cx.notify();
        }
    }

    pub fn sync_inspector_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let wf = self.active_workflow().cloned();
        if let Some(wf) = &wf {
            self.wf_name_input
                .update(cx, |i, cx| i.set_value(&wf.name, window, cx));
            self.wf_desc_input
                .update(cx, |i, cx| i.set_value(&wf.description, window, cx));
            self.wf_cwd_input
                .update(cx, |i, cx| i.set_value(&wf.cwd, window, cx));

            if let CanvasSelection::Node(nid) = &self.selection
                && let Some(node) = wf.node_by_id(nid)
            {
                self.node_label_input
                    .update(cx, |i, cx| i.set_value(&node.label, window, cx));
                match &node.kind {
                    WorkflowNodeKind::Trigger { trigger } => match trigger {
                        TriggerSpec::Schedule(s) => {
                            self.cron_input
                                .update(cx, |i, cx| i.set_value(&s.cron, window, cx));
                        }
                        TriggerSpec::Event(f) => {
                            self.filter_repo_input.update(cx, |i, cx| {
                                i.set_value(&f.repo_or_project, window, cx)
                            });
                            self.filter_branch_input.update(cx, |i, cx| {
                                i.set_value(&f.branch_or_label, window, cx)
                            });
                            self.filter_text_input.update(cx, |i, cx| {
                                i.set_value(&f.text_contains, window, cx)
                            });
                        }
                        TriggerSpec::Manual => {}
                    },
                    WorkflowNodeKind::Agent {
                        prompt,
                        model,
                        tools,
                        max_cost_usd,
                        timeout_secs,
                        ..
                    } => {
                        self.agent_prompt_input
                            .update(cx, |i, cx| i.set_value(prompt, window, cx));
                        self.agent_model_input
                            .update(cx, |i, cx| i.set_value(model, window, cx));
                        self.agent_tools_input
                            .update(cx, |i, cx| i.set_value(tools, window, cx));
                        let cost_s = max_cost_usd
                            .map(|c| format!("{c:.2}"))
                            .unwrap_or_default();
                        self.agent_cost_input
                            .update(cx, |i, cx| i.set_value(&cost_s, window, cx));
                        self.agent_timeout_input.update(cx, |i, cx| {
                            i.set_value(&timeout_secs.to_string(), window, cx)
                        });
                    }
                    WorkflowNodeKind::Tests {
                        command,
                        subdir,
                        timeout_secs,
                        ..
                    } => {
                        self.test_cmd_input
                            .update(cx, |i, cx| i.set_value(command, window, cx));
                        self.test_subdir_input
                            .update(cx, |i, cx| i.set_value(subdir, window, cx));
                        self.test_timeout_input.update(cx, |i, cx| {
                            i.set_value(&timeout_secs.to_string(), window, cx)
                        });
                    }
                    WorkflowNodeKind::Git {
                        branch,
                        commit_message,
                        pr_title,
                        pr_body,
                        custom_args,
                        ..
                    } => {
                        self.git_branch_input
                            .update(cx, |i, cx| i.set_value(branch, window, cx));
                        self.git_commit_input
                            .update(cx, |i, cx| i.set_value(commit_message, window, cx));
                        self.git_pr_title_input
                            .update(cx, |i, cx| i.set_value(pr_title, window, cx));
                        self.git_pr_body_input
                            .update(cx, |i, cx| i.set_value(pr_body, window, cx));
                        self.git_custom_input
                            .update(cx, |i, cx| i.set_value(custom_args, window, cx));
                    }
                    WorkflowNodeKind::Condition { pattern, .. } => {
                        self.cond_pattern_input
                            .update(cx, |i, cx| i.set_value(pattern, window, cx));
                    }
                    WorkflowNodeKind::Notify { title, body, .. } => {
                        self.notify_title_input
                            .update(cx, |i, cx| i.set_value(title, window, cx));
                        self.notify_body_input
                            .update(cx, |i, cx| i.set_value(body, window, cx));
                    }
                }
            }
        }
        self.syncing_inputs = false;
    }

    pub fn sync_webhook_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let cfg = self.snapshot.webhook.clone();
        self.webhook_port_input
            .update(cx, |i, cx| i.set_value(&cfg.port.to_string(), window, cx));
        self.secret_github_input
            .update(cx, |i, cx| i.set_value(&cfg.secrets.github, window, cx));
        self.secret_slack_input
            .update(cx, |i, cx| i.set_value(&cfg.secrets.slack, window, cx));
        self.secret_linear_input
            .update(cx, |i, cx| i.set_value(&cfg.secrets.linear, window, cx));
        self.secret_sentry_input
            .update(cx, |i, cx| i.set_value(&cfg.secrets.sentry, window, cx));
        self.syncing_inputs = false;
    }

    pub fn sync_custom_event_sample(
        &mut self,
        source: EventSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sim_event_source = source;
        let (_, body) = sample_webhook_payload(source);
        self.syncing_inputs = true;
        self.custom_event_json_input
            .update(cx, |i, cx| i.set_value(&body, window, cx));
        self.syncing_inputs = false;
        cx.notify();
    }

    pub fn mark_copied(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.copied_key = Some((key, Instant::now()));
        cx.notify();
    }

    pub fn is_recently_copied(&self, key: &'static str) -> bool {
        self.copied_key
            .is_some_and(|(k, at)| k == key && at.elapsed() < Duration::from_secs(2))
    }

    pub fn open_workflow_on_canvas(
        &mut self,
        wf_id: Uuid,
        run_id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_tab = AutomationsTab::Canvas;
        self.select_workflow(wf_id, window, cx);
        if let Some(rid) = run_id {
            self.active_run_id = Some(rid);
            self.run_drawer_open = true;
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.keystroke.key == "escape" {
            if self.wiring.is_some() {
                self.wiring = None;
                cx.notify();
                cx.stop_propagation();
            } else if self.template_menu_open {
                self.template_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            } else if self.confirm_delete_id.is_some() {
                self.confirm_delete_id = None;
                cx.notify();
                cx.stop_propagation();
            }
        }
        if (ev.keystroke.key == "backspace" || ev.keystroke.key == "delete")
            && self.active_tab == AutomationsTab::Canvas
            && self.focus_handle.is_focused(window)
        {
            match self.selection.clone() {
                CanvasSelection::Node(nid) => {
                    self.delete_node(&nid, window, cx);
                    cx.stop_propagation();
                }
                CanvasSelection::Edge(eid) => {
                    self.delete_edge(&eid, cx);
                    cx.stop_propagation();
                }
                CanvasSelection::None => {}
            }
        }
    }

    fn render_top_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let active_wf = self.active_workflow().cloned();
        let is_running = active_wf
            .as_ref()
            .and_then(|w| self.runtime.active_run_for_workflow(w.id))
            .is_some();

        let segmented_tabs = div()
            .p(px(2.5))
            .rounded(px(9.0))
            .bg(if tokens.is_dark {
                Hsla::white().opacity(0.05)
            } else {
                Hsla::black().opacity(0.045)
            })
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(AutomationsTab::ALL.iter().copied().map(|tab| {
                let selected = self.active_tab == tab;
                let btn = Button::new(SharedString::from(format!("auto-tab-{tab:?}")))
                    .label(tab.label())
                    .icon(tab.icon())
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        this.template_menu_open = false;
                        cx.notify();
                    }));
                if selected { btn.outline() } else { btn.ghost() }
            }));

        let wf_summary = active_wf.as_ref().map(|wf| {
            let trig = wf.trigger_spec();
            let trig_color = trigger_accent_color(&trig, &tokens, &kt);
            let wf_id = wf.id;
            let enabled = wf.enabled;
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .truncate()
                        .child(wf.name.clone()),
                )
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(trig_color.opacity(0.14))
                        .border_1()
                        .border_color(trig_color.opacity(0.32))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(trig_color)
                        .child(trig.short_label()),
                )
                .child(
                    Switch::new(SharedString::from(format!("wf-hdr-en-{}", wf_id)))
                        .checked(enabled)
                        .xsmall()
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.runtime.mutate_store(|st| {
                                if let Some(w) = st.workflows.iter_mut().find(|w| w.id == wf_id) {
                                    w.enabled = val;
                                    w.updated_at_ms = automations_now_ms();
                                }
                            });
                            this.snapshot = this.runtime.snapshot();
                            this.last_revision = this.runtime.revision();
                            cx.notify();
                        })),
                )
        });

        let action_group = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none()
            .when(active_wf.is_some(), |d| {
                d.child(
                    Button::new("auto-simulate-btn")
                        .label("Simulate")
                        .icon(IconName::FlaskConical)
                        .small()
                        .outline()
                        .disabled(is_running)
                        .tooltip("Dry-run workflow preflight without mutating git or files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = AutomationsTab::Canvas;
                            this.start_simulation(cx);
                        })),
                )
                .child(if is_running {
                    Button::new("auto-stop-btn")
                        .label("Stop")
                        .icon(IconName::Square)
                        .small()
                        .danger()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stop_active_run(cx);
                        }))
                        .into_any_element()
                } else {
                    Button::new("auto-run-live-btn")
                        .label("Run live")
                        .icon(IconName::Play)
                        .small()
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = AutomationsTab::Canvas;
                            this.start_live_run(cx);
                        }))
                        .into_any_element()
                })
            })
            .child(
                Button::new("auto-close-pane-btn")
                    .icon(IconName::X)
                    .small()
                    .ghost()
                    .tooltip("Close Automations")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(AutomationsPaneEvent::Close);
                    })),
            );

        let _ = window;
        div()
            .id("automations-top-bar")
            .w_full()
            .h(px(46.0))
            .px(px(14.0))
            .flex_none()
            .bg(tokens.pane_header_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(segmented_tabs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(self.active_tab == AutomationsTab::Canvas, |d| {
                        d.when_some(wf_summary, |d, el| d.child(el))
                    }),
            )
            .child(action_group)
            .into_any_element()
    }

    fn render_sidebar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;
        let selected_id = self.selected_workflow_id;
        let (wh_listening, wh_port, wh_err) = self.runtime.webhook_status();

        // Find next scheduled occurrence across enabled scheduled workflows.
        let now_ms = automations_now_ms();
        let tz = local_tz_offset_secs();
        let next_sched = self
            .snapshot
            .workflows
            .iter()
            .filter(|w| w.enabled)
            .filter_map(|w| match w.trigger_spec() {
                TriggerSpec::Schedule(s) => CronSchedule::parse(&s.cron)
                    .ok()
                    .and_then(|c| c.next_occurrence(now_ms, tz))
                    .map(|ts| (ts, w.name.clone())),
                _ => None,
            })
            .min_by_key(|(ts, _)| *ts);

        let filtered: Vec<AutomationWorkflow> = self
            .snapshot
            .workflows
            .iter()
            .filter(|wf| match self.sidebar_filter {
                SidebarFilter::All => true,
                SidebarFilter::Schedule => wf.trigger_spec().is_schedule(),
                SidebarFilter::Events => wf.trigger_spec().event_source().is_some(),
            })
            .cloned()
            .collect();

        let workflow_rows: Vec<AnyElement> = filtered
            .into_iter()
            .map(|wf| {
                let wf_id = wf.id;
                let selected = selected_id == Some(wf_id);
                let running = self.runtime.active_run_for_workflow(wf_id).is_some();
                let trig = wf.trigger_spec();
                let trig_c = trigger_accent_color(&trig, &tokens, &kt);
                let last_run = self
                    .snapshot
                    .runs
                    .iter()
                    .find(|r| r.workflow_id == wf_id)
                    .cloned();
                let confirming_delete = self.confirm_delete_id == Some(wf_id);

                div()
                    .id(SharedString::from(format!("wf-row-{}", wf_id)))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .when(selected, |d| {
                        d.bg(if tokens.is_dark {
                            Hsla::white().opacity(0.09)
                        } else {
                            Hsla::black().opacity(0.065)
                        })
                        .border_1()
                        .border_color(tokens.border_strong)
                    })
                    .when(!selected, |d| {
                        d.border_1()
                            .border_color(gpui_kit::transparent_black())
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_workflow(wf_id, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(if running {
                                                tokens.accent
                                            } else if wf.enabled {
                                                kt.success
                                            } else {
                                                tokens.text_faint.opacity(0.45)
                                            }),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_sans.clone())
                                            .text_size(px(12.0))
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if selected {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .truncate()
                                            .child(wf.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(format!("{} steps", wf.nodes.len())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(trigger_icon(&trig))
                                            .size(px(11.0))
                                            .text_color(trig_c),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .truncate()
                                            .child(trig.short_label()),
                                    ),
                            )
                            .when_some(last_run, |d, r| {
                                let st_c = run_status_color(r.status, r.mode, &tokens, &kt);
                                d.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(st_c.opacity(0.15))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.5))
                                        .text_color(st_c)
                                        .child(if r.mode == RunMode::Simulation {
                                            "SIM"
                                        } else {
                                            match r.status {
                                                RunStatus::Succeeded => "OK",
                                                RunStatus::Failed => "FAIL",
                                                RunStatus::Running | RunStatus::Queued => "RUN",
                                                RunStatus::Warning => "WARN",
                                                RunStatus::Cancelled => "STOP",
                                            }
                                        }),
                                )
                            }),
                    )
                    .when(confirming_delete, |d| {
                        d.child(
                            div()
                                .mt(px(4.0))
                                .pt(px(5.0))
                                .border_t_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(kt.danger)
                                        .child("Delete workflow?"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "wf-del-cancel-{wf_id}"
                                            )))
                                            .label("Cancel")
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_delete_id = None;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "wf-del-ok-{wf_id}"
                                            )))
                                            .label("Delete")
                                            .xsmall()
                                            .danger()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_workflow(wf_id, window, cx);
                                            })),
                                        ),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let template_popover = self.template_menu_open.then(|| {
            div()
                .id("auto-template-popover")
                .absolute()
                .top(px(42.0))
                .left(px(10.0))
                .right(px(10.0))
                .rounded(px(10.0))
                .bg(tokens.surface_dialog)
                .border_1()
                .border_color(tokens.border_strong)
                .shadow(popover_shadows(tokens.is_dark))
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text_faint)
                        .child("NEW WORKFLOW FROM BLUEPRINT"),
                )
                .children(WorkflowTemplateKind::ALL.iter().copied().map(|tpl| {
                    div()
                        .id(SharedString::from(format!("tpl-{tpl:?}")))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.add_workflow_from_template(tpl, window, cx);
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(tpl.label()),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child(tpl.subtitle()),
                        )
                }))
        });

        div()
            .id("automations-sidebar")
            .relative()
            .w(px(238.0))
            .h_full()
            .flex_none()
            .bg(if tokens.is_dark {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.45)
            } else {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.55)
            })
            .border_r_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_muted)
                            .child(format!("WORKFLOWS ({})", self.snapshot.workflows.len())),
                    )
                    .child(
                        Button::new("auto-new-wf-btn")
                            .label("New")
                            .icon(IconName::Plus)
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.template_menu_open = !this.template_menu_open;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px(px(10.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .children(SidebarFilter::ALL.iter().copied().map(|f| {
                        let active = self.sidebar_filter == f;
                        div()
                            .id(SharedString::from(format!("wf-flt-{f:?}")))
                            .flex_1()
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .when(active, |d| {
                                d.bg(tokens.accent.opacity(0.16))
                                    .border_1()
                                    .border_color(tokens.accent.opacity(0.35))
                            })
                            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sidebar_filter = f;
                                cx.notify();
                            }))
                            .child(f.label())
                    })),
            )
            .child(
                div()
                    .id("auto-wf-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(8.0))
                    .pb(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(workflow_rows),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(9.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .id("auto-sb-webhook-status")
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = AutomationsTab::Triggers;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .w(px(6.5))
                                            .h(px(6.5))
                                            .rounded_full()
                                            .bg(if wh_listening {
                                                kt.success
                                            } else if wh_err.is_some() {
                                                kt.danger
                                            } else {
                                                tokens.text_faint
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_muted)
                                            .child(if let Some(p) = wh_port {
                                                format!("Webhooks :{p}")
                                            } else if wh_err.is_some() {
                                                "Webhook port error".to_string()
                                            } else {
                                                "Webhooks paused".to_string()
                                            }),
                                    ),
                            )
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(tokens.text_faint),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                Icon::new(IconName::Clock)
                                    .size(px(11.0))
                                    .text_color(tokens.text_faint),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .truncate()
                                    .child(match next_sched {
                                        Some((ts, name)) => {
                                            let dt = CivilDateTime::from_unix_ms(ts, tz);
                                            format!("Next {} · {}", dt.format_short(), name)
                                        }
                                        None => "No active schedule".to_string(),
                                    }),
                            ),
                    ),
            )
            .when_some(template_popover, |d, el| d.child(el))
            .into_any_element()
    }
}

impl Render for AutomationsPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_theme = cx.global::<AppThemeState>();
        let tokens = app_theme.tokens.clone();
        let float_top_clearance = if app_theme.settings.layout == term_core::LayoutMode::Float {
            54.0
        } else {
            0.0
        };
        let header = self.render_top_header(window, cx);
        let sidebar = self.render_sidebar(window, cx);
        let main_body = match self.active_tab {
            AutomationsTab::Canvas => self.render_canvas_workspace(window, cx),
            AutomationsTab::Calendar => self.render_calendar_workspace(window, cx),
            AutomationsTab::Triggers => self.render_triggers_workspace(window, cx),
        };

        div()
            .id(SharedString::from(format!("automations-pane-{}", self.pane_id.0)))
            .key_context("Automations")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(tokens.pane_bg)
            .text_color(tokens.text)
            .font_family(tokens.ui_sans.clone())
            .when(float_top_clearance > 0.0, |d| d.pt(px(float_top_clearance)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.emit(AutomationsPaneEvent::Focused(this.pane_id));
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .child(sidebar)
                    .child(div().flex_1().min_w_0().h_full().child(main_body)),
            )
    }
}

// ── Shared Semantic Color & Icon Helpers ─────────────────────────────────────

pub(super) fn trigger_icon(trigger: &TriggerSpec) -> IconName {
    match trigger {
        TriggerSpec::Schedule(_) => IconName::CalendarClock,
        TriggerSpec::Event(e) => event_source_icon(e.source),
        TriggerSpec::Manual => IconName::Play,
    }
}

pub(super) fn event_source_icon(source: EventSource) -> IconName {
    match source {
        EventSource::GitHub => IconName::GitPullRequest,
        EventSource::Slack => IconName::MessageCircle,
        EventSource::Linear => IconName::Layers,
        EventSource::Sentry => IconName::Bug,
    }
}

pub(super) fn trigger_kind_icon(kind: RunTriggerKind) -> IconName {
    match kind {
        RunTriggerKind::Schedule => IconName::CalendarClock,
        RunTriggerKind::Event(src) => event_source_icon(src),
        RunTriggerKind::Manual => IconName::Play,
    }
}

pub(super) fn event_source_color(
    source: EventSource,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match source {
        EventSource::GitHub => tokens.ansi_palette[4],
        EventSource::Slack => tokens.ansi_palette[5],
        EventSource::Linear => tokens.ansi_palette[6],
        EventSource::Sentry => kt.danger,
    }
}

pub(super) fn trigger_accent_color(
    trigger: &TriggerSpec,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match trigger {
        TriggerSpec::Schedule(_) => tokens.accent,
        TriggerSpec::Event(e) => event_source_color(e.source, tokens, kt),
        TriggerSpec::Manual => tokens.text_muted,
    }
}

pub(super) fn trigger_kind_color(
    kind: RunTriggerKind,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match kind {
        RunTriggerKind::Schedule => tokens.accent,
        RunTriggerKind::Event(src) => event_source_color(src, tokens, kt),
        RunTriggerKind::Manual => tokens.text_muted,
    }
}

pub(super) fn node_kind_icon(kind: &WorkflowNodeKind) -> IconName {
    match kind {
        WorkflowNodeKind::Trigger { trigger } => trigger_icon(trigger),
        WorkflowNodeKind::Agent { .. } => IconName::Sparkles,
        WorkflowNodeKind::Tests { .. } => IconName::TestTubeDiagonal,
        WorkflowNodeKind::Git { .. } => IconName::GitBranch,
        WorkflowNodeKind::Condition { .. } => IconName::Split,
        WorkflowNodeKind::Notify { .. } => IconName::BellRing,
    }
}

pub(super) fn node_kind_color(
    kind: &WorkflowNodeKind,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match kind {
        WorkflowNodeKind::Trigger { trigger } => trigger_accent_color(trigger, tokens, kt),
        WorkflowNodeKind::Agent { .. } => tokens.accent,
        WorkflowNodeKind::Tests { .. } => tokens.ansi_palette[2],
        WorkflowNodeKind::Git { .. } => tokens.ansi_palette[3],
        WorkflowNodeKind::Condition { .. } => tokens.ansi_palette[5],
        WorkflowNodeKind::Notify { .. } => kt.info,
    }
}

pub(super) fn step_status_color(
    status: StepRunStatus,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match status {
        StepRunStatus::Pending => tokens.text_faint,
        StepRunStatus::Running => tokens.accent,
        StepRunStatus::Succeeded => kt.success,
        StepRunStatus::Warning => kt.warning,
        StepRunStatus::Failed => kt.danger,
        StepRunStatus::Skipped => tokens.text_faint,
        StepRunStatus::Cancelled => kt.warning,
    }
}

pub(super) fn run_status_color(
    status: RunStatus,
    mode: RunMode,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match status {
        RunStatus::Queued | RunStatus::Running => tokens.accent,
        RunStatus::Succeeded => {
            if mode == RunMode::Simulation {
                kt.info
            } else {
                kt.success
            }
        }
        RunStatus::Warning => kt.warning,
        RunStatus::Failed => kt.danger,
        RunStatus::Cancelled => tokens.text_muted,
    }
}

pub(super) fn edge_condition_color(
    cond: EdgeCondition,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> Hsla {
    match cond {
        EdgeCondition::Always => tokens.border_strong,
        EdgeCondition::OnSuccess => kt.success,
        EdgeCondition::OnFailure => kt.danger,
    }
}
