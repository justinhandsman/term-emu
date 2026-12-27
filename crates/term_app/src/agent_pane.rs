use crate::agent_canvas::{
    effort_index_for_ratio, effort_slider_ratio_from_x, render_ambient_agent_backdrop,
    render_dot_matrix_wordmark, render_mini_telemetry_bar, render_progress_ring,
    render_sailry_effort_track, render_working_ring, thinking_effort_colors,
};
use crate::motion::{
    nav_spring, popover_transition, progress_spring, sample_enter, sample_presence, slider_spring,
    smooth_reveal, spring_f32,
};
use crate::provider_assets::render_provider_svg;
use crate::theme::{AppThemeState, ThemeTokens, floating_shadows, popover_shadows, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, CursorStyle, DragMoveEvent,
    EmptyView, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, ScrollDelta,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, canvas, div, relative,
};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use term_core::{
    AcpAgentSession, AgentChatStyle, AgentComposerShape, AgentConfigOption, AgentDiffViewStyle,
    AgentElicitationPrompt, AgentHeroStyle, AgentInlineDiff, AgentIsolationMode,
    AgentPendingAlert, AgentPermissionPrompt, AgentRunStatus, AgentSlashCommand,
    AgentSubagentWorker, AgentToolCall, AgentToolCategory, AgentToolDisplay, AgentToolStatus,
    AgentTranscriptItem, AgentTranscriptState, AgentUserBubbleStyle, ContextSliceRole,
    CustomMcpServer, EPHEMERAL_SANDBOX_INSTALL_CMD, IsolationInfraStatus, LAYERFS_INSTALL_CMD,
    LayerFsWorkspaceInfo, McpServerEntry, PaneId, build_isolation_mcp_servers,
    collect_git_modified_paths, compute_context_breakdown, compute_word_diff,
    default_notify_socket_path, detect_git_context, detect_isolation_infra, discover_mcp_servers,
    ensure_ephemeral_sandbox_gateway, ensure_layerfs_home_ready, isolation_env_vars,
    layerfs_branch_publish, layerfs_mount_isolated_workspace, layerfs_workspace_commit,
    layerfs_workspace_status, layerfs_workspace_unmount, load_omp_live_config, now_unix_ms,
};

#[derive(Clone, Copy)]
struct ThinkingSliderDrag {
    pane_key: u64,
}

#[derive(Debug, Clone)]
pub enum AgentPaneEvent {
    Focused(PaneId),
    ReturnToTerminal {
        pane_id: PaneId,
    },
    SwitchToCli {
        pane_id: PaneId,
        session_id: Option<String>,
    },
    SessionIdChanged {
        pane_id: PaneId,
        session_id: Option<String>,
    },
    OpenFile {
        path: PathBuf,
    },
    OpenAgentSettings,
    RunInTerminal {
        command: String,
    },
    Alert {
        pane_id: PaneId,
        alert: AgentPendingAlert,
    },
    ToggleMcpServer {
        name: String,
        enabled: bool,
    },
    AddCustomMcpServer(CustomMcpServer),
    RemoveCustomMcpServer {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveOverlay {
    None,
    ModelAndProvider,
    ContextBreakdown,
    TodoPane,
    McpDrawer,
    WorkspacePopover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NewMcpTransportKind {
    #[default]
    Stdio,
    Http,
    Sse,
}

impl NewMcpTransportKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "Stdio",
            Self::Http => "HTTP",
            Self::Sse => "SSE",
        }
    }

    fn wire_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// Native TermEmu Agent Frontend pane powered by `omp --mode acp`, MCP,
/// **LayerFS** (`Ephemeral-AI-Lab/layerfs`), and **Ephemeral Sandbox**.
///
/// Designed around Sailry Harness + original TermEmu's editorial harness architecture:
/// - Translucent glass canvas with animated dot-matrix `TermEmu` hero & 4 color-coded quick cards
/// - Borderless editorial transcript with warm italic thinking narratives, single-line tool rows,
///   syntax-framed Bash/Eval shell cards, and inline word-level diffs
/// - Subagents & background jobs dock fused right above the composer (click any card to enter
///   the live Worker Inspector, `Esc` to return to Main)
/// - Inline horizontal context progress bar (`30% ────── 1M`), docked Sailry effort slider +
///   model picker, and single-bar floating composer with checkout/branch/LayerFS telemetry.
pub struct AgentPaneView {
    pub pane_id: PaneId,
    focus_handle: FocusHandle,
    pub cwd: PathBuf,
    git_branch: Option<String>,
    git_dirty_count: usize,
    session: Option<AcpAgentSession>,
    start_error: Option<String>,
    snapshot: AgentTranscriptState,
    last_revision: u64,
    last_content_fingerprint: (usize, usize),
    auto_follow: bool,
    last_scroll_top: f32,
    last_scroll_max_y: f32,
    pinned_start_turn: Option<usize>,
    active_rail_turn: Option<usize>,
    force_scroll_to_bottom: bool,
    last_emitted_sid: Option<String>,
    composer: Entity<TextareaState>,
    composer_focused: bool,
    prompt_history: Vec<String>,
    history_cursor: Option<usize>,
    transcript_scroll: ScrollHandle,
    worker_scroll: ScrollHandle,
    overlay: ActiveOverlay,
    thinking_slider_bounds: Rc<Cell<(f32, f32)>>,
    thinking_drag_ratio: Option<f32>,
    local_thinking_override: Option<String>,
    omp_compaction_cfg: (bool, u32, u32),
    model_search_input: Entity<InputState>,
    selected_provider_filter: Option<String>,
    mcp_add_open: bool,
    mcp_name_input: Entity<InputState>,
    mcp_target_input: Entity<InputState>,
    mcp_new_transport: NewMcpTransportKind,
    workers_dock_expanded: bool,
    queue_expanded: bool,
    inspecting_worker_id: Option<String>,
    expanded_read_groups: HashSet<String>,
    expanded_work_groups: HashSet<String>,
    collapsed_work_groups: HashSet<String>,
    extra_visible_turns: usize,
    pending_scroll_to_user_turn: Option<usize>,
    copied_item: Option<(String, u64)>,
    diff_style_override: Option<AgentDiffViewStyle>,
    elicitation_answers: HashMap<String, HashMap<String, String>>,
    isolation_infra: IsolationInfraStatus,
    layerfs_workspace: Option<LayerFsWorkspaceInfo>,
    layerfs_busy: bool,
    layerfs_feedback: Option<(String, bool)>,
    anim_phase: f32,
    anim_tick: u64,
    last_anim_frame: Instant,
    stream_reveal_bytes: HashMap<String, f32>,
    _poll_task: Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<AgentPaneEvent> for AgentPaneView {}

impl Focusable for AgentPaneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }
}

impl AgentPaneView {
    pub fn new(
        pane_id: PaneId,
        cwd: PathBuf,
        resume_session_id: Option<String>,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .placeholder("Describe what you want to accomplish…")
                .soft_wrap(true)
                .submit_on_enter(true);
            st.set_auto_grow(2, 7, cx);
            st
        });
        let model_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search models or providers…"));
        let mcp_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Server name (e.g. github)"));
        let mcp_target_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("npx -y @modelcontextprotocol/server-filesystem .")
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&composer, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Focus => {
                    this.composer_focused = true;
                    cx.emit(AgentPaneEvent::Focused(this.pane_id));
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.composer_focused = false;
                    cx.notify();
                }
                InputEvent::Change => {
                    this.history_cursor = None;
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, shift } => {
                    if !*shift {
                        this.submit_composer(*secondary, window, cx);
                    }
                }
            }
        }));
        subs.push(cx.subscribe(&model_search_input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));

        let git_ctx = detect_git_context(&cwd);
        let git_branch = git_ctx.as_ref().and_then(|g| g.branch.clone());
        let git_dirty_count = collect_git_modified_paths(&cwd).len();
        let (omp_override, mcp_servers) = collect_effective_mcp_servers(&cwd, cx);
        let isolation_infra = detect_isolation_infra();
        let isolation_mode = cx.global::<AppThemeState>().settings.agent_isolation_mode;
        let layerfs_store = cx
            .global::<AppThemeState>()
            .settings
            .agent_layerfs_store
            .clone();

        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        env_extra.extend(isolation_env_vars());

        let (session, start_error, snapshot) = match AcpAgentSession::start(
            cwd.clone(),
            resume_session_id,
            omp_override.as_deref(),
            mcp_servers.clone(),
            env_extra,
        ) {
            Ok(sess) => {
                if let Some(prompt) = initial_prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    sess.send_prompt(prompt);
                }
                let snap = sess.snapshot();
                (Some(sess), None, snap)
            }
            Err(err) => {
                let mut snap = AgentTranscriptState::new(cwd.clone(), mcp_servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                (None, Some(err.to_string()), snap)
            }
        };

        // Automatic background bootstrap for LayerFS, Ephemeral Sandbox & OMP compaction thresholds
        let is_driver = std::env::var_os("GPUI_KIT_DRIVER").is_some();
        let auto_cwd = cwd.clone();
        let omp_override_bg = omp_override.clone();
        if !is_driver {
            cx.spawn(async move |this, cx| {
                let (infra_after, mounted_ws, feedback, omp_comp) = cx
                    .background_executor()
                    .spawn(async move {
                        let omp_cfg = load_omp_live_config(omp_override_bg.as_deref());
                        let omp_comp = (
                            omp_cfg.compaction_enabled,
                            omp_cfg.compaction_threshold_percent,
                            omp_cfg.compaction_reserve_tokens,
                        );
                        let _ = ensure_layerfs_home_ready();
                        let _ = ensure_ephemeral_sandbox_gateway();
                        let infra = detect_isolation_infra();
                        let should_auto_mount = matches!(
                            isolation_mode,
                            AgentIsolationMode::Auto | AgentIsolationMode::LayerFsHost
                        ) && infra.layerfs_fully_ready()
                            && is_safe_project_dir_for_auto_layerfs(&auto_cwd);
                        if should_auto_mount {
                            let branch = format!("agent-{}", now_unix_ms() % 100_000);
                            match layerfs_mount_isolated_workspace(&auto_cwd, &layerfs_store, &branch) {
                                Ok(ws) => (
                                    detect_isolation_infra(),
                                    Some(ws),
                                    Some((format!("Auto-mounted LayerFS branch {}", branch), false)),
                                    omp_comp,
                                ),
                                Err(err) => (
                                    detect_isolation_infra(),
                                    None,
                                    Some((format!("LayerFS auto-mount skipped: {err}"), false)),
                                    omp_comp,
                                ),
                            }
                        } else {
                            (infra, None, None, omp_comp)
                        }
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.omp_compaction_cfg = omp_comp;
                    view.isolation_infra = infra_after;
                    if let Some(ws) = mounted_ws
                        && view.layerfs_workspace.is_none()
                        && !view.has_conversation()
                    {
                        let mount_path = ws.mount_path.clone();
                        view.layerfs_workspace = Some(ws);
                        view.cwd = mount_path.clone();
                        let (_, servers) = collect_effective_mcp_servers(&mount_path, cx);
                        if let Some(sess) = &view.session {
                            sess.reset_with_workspace(mount_path, servers);
                        }
                    }
                    if let Some(fb) = feedback
                        && view.layerfs_feedback.is_none()
                    {
                        view.layerfs_feedback = Some(fb);
                    }
                    cx.notify();
                });
            })
            .detach();
        }

        let last_revision = snapshot.revision;
        let last_content_fingerprint = transcript_content_fingerprint(&snapshot);
        let mut initial_stream_bytes = HashMap::new();
        for it in &snapshot.items {
            match it {
                AgentTranscriptItem::Assistant { id, text }
                | AgentTranscriptItem::Thinking { id, text, .. } => {
                    initial_stream_bytes.insert(id.clone(), text.len() as f32);
                }
                _ => {}
            }
        }
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let fast_poll = this
                    .read_with(cx, |view, _| {
                        view.snapshot.status.is_busy()
                            || view.snapshot.active_subagent_count() > 0
                    })
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(Duration::from_millis(if fast_poll { 16 } else { 55 }))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        view.poll_session(cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        });

        let focus_handle = cx.focus_handle();
        Self {
            pane_id,
            focus_handle,
            cwd,
            git_branch,
            git_dirty_count,
            session,
            start_error,
            snapshot,
            last_revision,
            last_content_fingerprint,
            auto_follow: true,
            last_scroll_top: 0.0,
            last_scroll_max_y: 0.0,
            pinned_start_turn: None,
            active_rail_turn: None,
            force_scroll_to_bottom: false,
            last_emitted_sid: None,
            composer,
            composer_focused: true,
            prompt_history: Vec::new(),
            history_cursor: None,
            transcript_scroll: ScrollHandle::new(),
            worker_scroll: ScrollHandle::new(),
            overlay: ActiveOverlay::None,
            thinking_slider_bounds: Rc::new(Cell::new((0.0, 1.0))),
            thinking_drag_ratio: None,
            local_thinking_override: None,
            omp_compaction_cfg: (true, 40, 16_384),
            model_search_input,
            selected_provider_filter: None,
            mcp_add_open: false,
            mcp_name_input,
            mcp_target_input,
            mcp_new_transport: NewMcpTransportKind::Stdio,
            workers_dock_expanded: true,
            queue_expanded: false,
            inspecting_worker_id: None,
            expanded_read_groups: HashSet::new(),
            expanded_work_groups: HashSet::new(),
            collapsed_work_groups: HashSet::new(),
            extra_visible_turns: 0,
            pending_scroll_to_user_turn: None,
            copied_item: None,
            diff_style_override: None,
            elicitation_answers: HashMap::new(),
            isolation_infra,
            layerfs_workspace: None,
            layerfs_busy: false,
            layerfs_feedback: None,
            anim_phase: 0.0,
            anim_tick: 0,
            last_anim_frame: Instant::now(),
            stream_reveal_bytes: initial_stream_bytes,
            _poll_task: poll_task,
            _subs: subs,
        }
    }

    pub fn session_id(&self) -> Option<String> {
        self.session
            .as_ref()
            .and_then(AcpAgentSession::session_id)
            .or_else(|| self.snapshot.session_id.clone())
    }

    pub fn sync_mcp_servers_from_settings(&mut self, reconnect: bool, cx: &mut Context<Self>) {
        let (_, servers) = collect_effective_mcp_servers(&self.cwd, cx);
        self.snapshot.active_mcp_servers = servers.clone();
        if reconnect && let Some(sess) = &self.session {
            sess.reset_with_mcp_servers(servers);
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn is_transcript_near_bottom(&self) -> bool {
        let max_y = f32::from(self.transcript_scroll.max_offset().y).abs();
        let cur_y = (-f32::from(self.transcript_scroll.offset().y)).max(0.0);
        (max_y - cur_y) <= 40.0
    }

    fn show_jump_to_latest(&self) -> bool {
        let max_y = f32::from(self.transcript_scroll.max_offset().y).abs();
        !self.auto_follow && max_y > 60.0 && !self.is_transcript_near_bottom()
    }

    /// Original TermEmu `TranscriptWindow` scroll-wheel behavior: scrolling up immediately
    /// pauses `auto_follow` and pins the visible history window so streaming never yanks
    /// what the user is reading; scrolling back within 28px of the end resumes following.
    fn handle_transcript_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta_y_px = match event.delta {
            ScrollDelta::Lines(delta) => delta.y * 28.0,
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
        };
        if delta_y_px.abs() < f32::EPSILON {
            return;
        }
        let max_scroll_y = f32::from(self.transcript_scroll.max_offset().y).abs();
        let scroll_top = (-f32::from(self.transcript_scroll.offset().y)).max(0.0);
        if delta_y_px > 0.0 {
            if max_scroll_y > 4.0 && self.auto_follow {
                self.auto_follow = false;
                cx.notify();
            }
        } else if !self.auto_follow && scroll_top - delta_y_px >= max_scroll_y - 28.0 {
            self.auto_follow = true;
            self.pinned_start_turn = None;
            self.active_rail_turn = None;
            self.transcript_scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.auto_follow = true;
        self.pinned_start_turn = None;
        self.active_rail_turn = None;
        self.force_scroll_to_bottom = true;
        self.transcript_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn apply_thinking_level(&mut self, think_id: &str, value: &str, cx: &mut Context<Self>) {
        self.local_thinking_override = Some(value.to_string());
        if let Some(sess) = &self.session {
            sess.set_config_option(think_id, value);
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn copy_text_with_feedback(&mut self, key: impl Into<String>, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_item = Some((key.into(), self.anim_tick.wrapping_add(36)));
        cx.notify();
    }

    fn is_copied(&self, key: &str) -> bool {
        self.copied_item
            .as_ref()
            .is_some_and(|(k, _)| k == key)
    }

    /// Pulls any newer session snapshot immediately (used by both the adaptive background poll
    /// loop and the 120Hz render pass so streamed tokens enter the smooth reveal buffer without
    /// waiting for a coarse polling tick).
    fn sync_session_snapshot(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;

        if let Some(sess) = &self.session {
            if let Some(alert) = sess.take_pending_alert() {
                cx.emit(AgentPaneEvent::Alert {
                    pane_id: self.pane_id,
                    alert,
                });
            }
            let rev = sess.revision();
            if rev != self.last_revision {
                self.last_revision = rev;
                self.snapshot = sess.snapshot();
                if self.snapshot.config_option("thought_level").is_some()
                    || self.snapshot.config_option("thinking").is_some()
                {
                    self.local_thinking_override = None;
                }
                if self.snapshot.session_id != self.last_emitted_sid {
                    self.last_emitted_sid = self.snapshot.session_id.clone();
                    cx.emit(AgentPaneEvent::SessionIdChanged {
                        pane_id: self.pane_id,
                        session_id: self.last_emitted_sid.clone(),
                    });
                }
                let new_fp = transcript_content_fingerprint(&self.snapshot);
                let content_grew = new_fp.0 > self.last_content_fingerprint.0
                    || new_fp.1 > self.last_content_fingerprint.1;
                self.last_content_fingerprint = new_fp;
                if self.force_scroll_to_bottom || (content_grew && self.auto_follow) {
                    self.transcript_scroll.scroll_to_bottom();
                    self.force_scroll_to_bottom = false;
                }
                changed = true;
            }
        }
        changed
    }

    fn poll_session(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.sync_session_snapshot(cx);

        self.anim_tick = self.anim_tick.wrapping_add(1);
        if let Some((_, expire_tick)) = self.copied_item
            && self.anim_tick >= expire_tick
        {
            self.copied_item = None;
            changed = true;
        }

        if changed {
            cx.notify();
        }
    }

    /// Advances the 120Hz smooth streaming reveal cursors for all live Assistant & Thinking
    /// blocks so chunky provider bursts glide word-by-word instead of popping in blocks.
    /// Returns `true` while any item is still catching up to its full text.
    fn advance_smooth_stream(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let is_streaming = self.snapshot.status.is_busy();
        let mut catching_up = false;

        for item in &self.snapshot.items {
            let (id, full_len) = match item {
                AgentTranscriptItem::Assistant { id, text }
                | AgentTranscriptItem::Thinking { id, text, .. } => (id, text.len()),
                _ => continue,
            };
            let target = full_len as f32;
            if reduce_motion {
                self.stream_reveal_bytes.insert(id.clone(), target);
                continue;
            }
            let cur = self
                .stream_reveal_bytes
                .entry(id.clone())
                .or_insert_with(|| if is_streaming { 0.0 } else { target });
            if *cur > target {
                *cur = target;
            } else if *cur < target {
                let lag = target - *cur;
                let rate = (125.0 + lag * 7.5).clamp(125.0, 2400.0);
                *cur = (*cur + rate * dt).min(target);
                if target - *cur <= 1.0 {
                    *cur = target;
                } else {
                    catching_up = true;
                }
            }
        }

        catching_up
    }

    fn visible_stream_text<'a>(&self, id: &str, full: &'a str) -> (&'a str, bool) {
        let Some(&cur) = self.stream_reveal_bytes.get(id) else {
            return (full, false);
        };
        let cap = cur.floor() as usize;
        if cap >= full.len() {
            return (full, false);
        }
        (smooth_stream_prefix(full, cap), true)
    }

    fn has_conversation(&self) -> bool {
        self.snapshot.items.iter().any(|it| {
            matches!(
                it,
                AgentTranscriptItem::User { .. }
                    | AgentTranscriptItem::Tool(_)
                    | AgentTranscriptItem::Permission(_)
                    | AgentTranscriptItem::Elicitation(_)
            )
        })
    }

    fn submit_composer(&mut self, follow_up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.prompt_history.last().map(String::as_str) != Some(text.as_str()) {
            self.prompt_history.push(text.clone());
            if self.prompt_history.len() > 64 {
                self.prompt_history.remove(0);
            }
        }
        self.history_cursor = None;
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        if follow_up && matches!(self.snapshot.status, AgentRunStatus::Streaming) {
            if let Some(sess) = &self.session {
                self.overlay = ActiveOverlay::None;
                sess.send_steering(&text, false);
                self.poll_session(cx);
                cx.notify();
            }
        } else {
            self.send_prompt_text(&text, cx);
        }
    }

    fn send_prompt_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(sess) = &self.session {
            self.overlay = ActiveOverlay::None;
            self.thinking_drag_ratio = None;
            self.inspecting_worker_id = None;
            self.auto_follow = true;
            self.pinned_start_turn = None;
            self.active_rail_turn = None;
            self.force_scroll_to_bottom = true;
            sess.send_prompt(text);
            self.poll_session(cx);
            self.transcript_scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn restart_session(&mut self, cx: &mut Context<Self>) {
        let (omp_override, servers) = collect_effective_mcp_servers(&self.cwd, cx);
        self.inspecting_worker_id = None;
        self.overlay = ActiveOverlay::None;
        self.stream_reveal_bytes.clear();
        if let Some(sess) = &self.session {
            sess.reset_with_workspace(self.cwd.clone(), servers);
            self.poll_session(cx);
            cx.notify();
            return;
        }

        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), self.pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        match AcpAgentSession::start(
            self.cwd.clone(),
            None,
            omp_override.as_deref(),
            servers.clone(),
            env_extra,
        ) {
            Ok(sess) => {
                self.start_error = None;
                self.snapshot = sess.snapshot();
                self.last_revision = self.snapshot.revision;
                self.session = Some(sess);
            }
            Err(err) => {
                self.start_error = Some(err.to_string());
                let mut snap = AgentTranscriptState::new(self.cwd.clone(), servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                self.snapshot = snap;
            }
        }
        cx.notify();
    }

    fn submit_new_mcp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.mcp_name_input.read(cx).value().trim().to_string();
        let target = self.mcp_target_input.read(cx).value().trim().to_string();
        if name.is_empty() || target.is_empty() {
            return;
        }
        let entry = match self.mcp_new_transport {
            NewMcpTransportKind::Stdio => {
                let mut parts = target.split_whitespace();
                let Some(cmd) = parts.next() else { return };
                let args: Vec<String> = parts.map(str::to_string).collect();
                CustomMcpServer {
                    name,
                    transport: "stdio".to_string(),
                    command: cmd.to_string(),
                    args,
                    url: String::new(),
                    enabled: true,
                }
            }
            NewMcpTransportKind::Http | NewMcpTransportKind::Sse => CustomMcpServer {
                name,
                transport: self.mcp_new_transport.wire_str().to_string(),
                command: String::new(),
                args: Vec::new(),
                url: target,
                enabled: true,
            },
        };
        self.mcp_name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.mcp_target_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.mcp_add_open = false;
        cx.emit(AgentPaneEvent::AddCustomMcpServer(entry));
        cx.notify();
    }

    fn mount_layerfs_workspace(&mut self, cx: &mut Context<Self>) {
        if self.layerfs_busy {
            return;
        }
        let source_dir = self.cwd.clone();
        let store_name = cx
            .global::<AppThemeState>()
            .settings
            .agent_layerfs_store
            .clone();
        let branch = format!("agent-{}", now_unix_ms() % 100_000);
        self.layerfs_busy = true;
        self.layerfs_feedback = Some(("Mounting LayerFS isolated host workspace…".into(), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    layerfs_mount_isolated_workspace(&source_dir, &store_name, &branch)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match result {
                    Ok(info) => {
                        let mount_path = info.mount_path.clone();
                        view.layerfs_feedback = Some((
                            format!("Mounted {} at {}", info.branch, mount_path.display()),
                            false,
                        ));
                        view.layerfs_workspace = Some(info);
                        view.cwd = mount_path.clone();
                        let (_, servers) = collect_effective_mcp_servers(&mount_path, cx);
                        if let Some(sess) = &view.session {
                            sess.reset_with_workspace(mount_path, servers);
                        }
                    }
                    Err(err) => {
                        view.layerfs_feedback = Some((err.to_string(), true));
                    }
                }
                view.isolation_infra = detect_isolation_infra();
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_layerfs_status(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.layerfs_workspace.as_ref().map(|w| w.handle.clone()) else {
            self.isolation_infra = detect_isolation_infra();
            cx.notify();
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { layerfs_workspace_status(&handle) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                if let Ok(changes) = res
                    && let Some(ws) = &mut view.layerfs_workspace
                {
                    let count = changes.len();
                    ws.changed_files = changes;
                    view.layerfs_feedback =
                        Some((format!("{count} modified file(s) in LayerFS workspace"), false));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn commit_layerfs_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.layerfs_workspace.as_ref().map(|w| w.handle.clone()) else {
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    layerfs_workspace_commit(&handle, "TermEmu OMP agent checkpoint")
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match res {
                    Ok(commit) => {
                        view.layerfs_feedback =
                            Some((format!("Committed LayerFS checkpoint ({commit})"), false));
                    }
                    Err(e) => {
                        view.layerfs_feedback = Some((e.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn publish_layerfs_branch(&mut self, cx: &mut Context<Self>) {
        let Some((project, branch)) = self
            .layerfs_workspace
            .as_ref()
            .map(|w| (w.project.clone(), w.branch.clone()))
        else {
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { layerfs_branch_publish(&project, &branch) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match res {
                    Ok(c) => {
                        view.layerfs_feedback =
                            Some((format!("Published branch to main ({c})"), false));
                    }
                    Err(e) => {
                        view.layerfs_feedback = Some((e.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn unmount_layerfs_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.layerfs_workspace.as_ref().map(|w| w.handle.clone()) else {
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { layerfs_workspace_unmount(&handle) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match res {
                    Ok(()) => {
                        view.layerfs_workspace = None;
                        view.layerfs_feedback = Some(("Unmounted LayerFS workspace".into(), false));
                    }
                    Err(e) => {
                        view.layerfs_feedback = Some((e.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn effective_diff_style(&self, cx: &App) -> AgentDiffViewStyle {
        self.diff_style_override
            .unwrap_or(cx.global::<AppThemeState>().settings.agent_diff_style)
    }

    fn session_diff_totals(&self) -> (usize, usize) {
        let mut added = 0;
        let mut removed = 0;
        for item in &self.snapshot.items {
            if let AgentTranscriptItem::Tool(tc) = item {
                if let Some(d) = &tc.diff {
                    let (a, r) = d.line_stats();
                    added += a;
                    removed += r;
                }
                for d in &tc.extra_diffs {
                    let (a, r) = d.line_stats();
                    added += a;
                    removed += r;
                }
            }
        }
        (added, removed)
    }

    fn pending_approval_counts(&self) -> (usize, usize) {
        let mut perms = 0;
        let mut asks = 0;
        for item in &self.snapshot.items {
            match item {
                AgentTranscriptItem::Permission(p) if p.resolved.is_none() => perms += 1,
                AgentTranscriptItem::Elicitation(e) if e.resolved.is_none() => asks += 1,
                _ => {}
            }
        }
        (perms, asks)
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
            && !ev.keystroke.modifiers.alt
            && ev.keystroke.key.eq_ignore_ascii_case("c")
        {
            if self.snapshot.status.is_busy()
                && let Some(sess) = &self.session
            {
                sess.cancel_turn();
            }
            cx.emit(AgentPaneEvent::ReturnToTerminal {
                pane_id: self.pane_id,
            });
            cx.stop_propagation();
            return;
        }
        if ev.keystroke.key == "escape" {
            if self.overlay != ActiveOverlay::None {
                self.overlay = ActiveOverlay::None;
                self.thinking_drag_ratio = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.inspecting_worker_id.is_some() {
                self.inspecting_worker_id = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.snapshot.status.is_busy()
                && let Some(sess) = &self.session
            {
                sess.cancel_turn();
                self.poll_session(cx);
                cx.stop_propagation();
            }
            return;
        }
        if !self.composer.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        if ev.keystroke.key == "up"
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
            && !self.prompt_history.is_empty()
        {
            let cur_val = self.composer.read(cx).value().to_string();
            if cur_val.is_empty() || self.history_cursor.is_some() {
                let next_idx = match self.history_cursor {
                    None => self.prompt_history.len().saturating_sub(1),
                    Some(i) => i.saturating_sub(1),
                };
                if let Some(prev) = self.prompt_history.get(next_idx).cloned() {
                    self.history_cursor = Some(next_idx);
                    self.composer.update(cx, |st, cx| {
                        st.set_value(prev, window, cx);
                    });
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if ev.keystroke.key == "enter"
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
        {
            let follow_up = ev.keystroke.modifiers.alt;
            self.submit_composer(follow_up, window, cx);
            cx.stop_propagation();
        }
    }

    // ── Slim Sailry-style Top Bar (36px, whisper hairline, zero clutter) ────

    fn render_header(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = tokens.is_dark;
        let border_c = if is_dark {
            Hsla::white().opacity(0.07)
        } else {
            Hsla::black().opacity(0.08)
        };
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.07)
        } else {
            Hsla::black().opacity(0.06)
        };

        let title_text = if let Some(wid) = &self.inspecting_worker_id {
            self.snapshot
                .subagents
                .iter()
                .find(|w| &w.id == wid)
                .map(|w| w.description.clone())
                .unwrap_or_else(|| "Subagent Worker".to_string())
        } else {
            self.snapshot
                .session_title
                .clone()
                .unwrap_or_else(|| "New conversation".to_string())
        };

        let mcp_count = self.snapshot.enabled_mcp_count();
        let mcp_has_warn = !self.snapshot.startup_warnings.is_empty();
        let layerfs_active = self.layerfs_workspace.is_some();

        div()
            .id(("agent-header", self.pane_id.0.as_u128() as usize))
            .h(px(36.0))
            .flex_shrink_0()
            .px(px(14.0))
            .border_b_1()
            .border_color(border_c)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                // Left: optional `[← Main]` button + subtle title + OMP version dot
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(self.inspecting_worker_id.is_some(), |el| {
                        el.child(
                            div()
                                .id("agent-back-to-main")
                                .cursor_pointer()
                                .h(px(23.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(rgb_hex(0xC99E57).opacity(0.18))
                                .border_1()
                                .border_color(rgb_hex(0xC99E57).opacity(0.45))
                                .hover(|s| s.bg(rgb_hex(0xC99E57).opacity(0.28)))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.inspecting_worker_id = None;
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::ArrowLeft).size(px(11.0)))
                                .child("Main"),
                        )
                    })
                    .child(
                        Icon::new(IconName::Cpu)
                            .size(px(13.0))
                            .text_color(rgb_hex(0x8AC5BD)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child(title_text),
                    )
                    .when_some(self.snapshot.agent_version.clone(), |el, ver| {
                        el.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child(format!("omp v{ver}")),
                        )
                    }),
            )
            .child(
                // Right: subtle Sailry-style icon cluster + LayerFS / MCP + New + Settings + ACP|CLI
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    // Multi-agent indicator dots when subagents exist
                    .when(!self.snapshot.subagents.is_empty(), |el| {
                        let running = self.snapshot.active_subagent_count();
                        let total = self.snapshot.subagents.len();
                        el.child(
                            div()
                                .id("hdr-agents-cluster")
                                .cursor_pointer()
                                .h(px(23.0))
                                .px(px(7.0))
                                .rounded(px(6.0))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workers_dock_expanded = !this.workers_dock_expanded;
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::Workflow)
                                        .size(px(11.5))
                                        .text_color(if running > 0 {
                                            rgb_hex(0xE8B968)
                                        } else {
                                            rgb_hex(0x5EB878)
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_muted)
                                        .child(if running > 0 {
                                            format!("{running}/{total} Agents")
                                        } else {
                                            format!("{total} Agents")
                                        }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("agent-workspace-pill")
                            .cursor_pointer()
                            .h(px(23.0))
                            .px(px(7.5))
                            .rounded(px(6.0))
                            .bg(if self.overlay == ActiveOverlay::WorkspacePopover || layerfs_active
                            {
                                rgb_hex(0x4C847E).opacity(0.22)
                            } else {
                                Hsla::transparent_black()
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(11.0))
                            .text_color(if layerfs_active {
                                rgb_hex(0x8AC5BD)
                            } else {
                                tokens.text_muted
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = if this.overlay == ActiveOverlay::WorkspacePopover {
                                    ActiveOverlay::None
                                } else {
                                    this.isolation_infra = detect_isolation_infra();
                                    ActiveOverlay::WorkspacePopover
                                };
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Layers).size(px(11.5)))
                            .child(if let Some(ws) = &self.layerfs_workspace {
                                format!("LayerFS · {}", ws.branch)
                            } else {
                                "LayerFS".to_string()
                            }),
                    )
                    .child(
                        div()
                            .id("agent-mcp-pill")
                            .cursor_pointer()
                            .h(px(23.0))
                            .px(px(7.5))
                            .rounded(px(6.0))
                            .bg(if self.overlay == ActiveOverlay::McpDrawer {
                                hover_bg
                            } else {
                                Hsla::transparent_black()
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = if this.overlay == ActiveOverlay::McpDrawer {
                                    ActiveOverlay::None
                                } else {
                                    ActiveOverlay::McpDrawer
                                };
                                cx.notify();
                            }))
                            .child(
                                Icon::new(IconName::Blocks)
                                    .size(px(11.5))
                                    .text_color(if mcp_has_warn {
                                        rgb_hex(0xF59E0B)
                                    } else {
                                        rgb_hex(0x8AC5BD)
                                    }),
                            )
                            .child(format!("MCP · {mcp_count}")),
                    )
                    .child(
                        Button::new("agent-new-session")
                            .icon(IconName::Plus)
                            .ghost()
                            .xsmall()
                            .tooltip("New conversation")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.restart_session(cx);
                            })),
                    )
                    .child(
                        Button::new("agent-open-settings")
                            .icon(IconName::Settings)
                            .ghost()
                            .xsmall()
                            .tooltip("Agent & OMP settings (⌘3)")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(AgentPaneEvent::OpenAgentSettings);
                            })),
                    )
                    .child(
                        div()
                            .ml(px(3.0))
                            .h(px(22.0))
                            .p(px(2.0))
                            .rounded(px(6.0))
                            .bg(if is_dark {
                                Hsla::white().opacity(0.06)
                            } else {
                                Hsla::black().opacity(0.06)
                            })
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .h(px(18.0))
                                    .px(px(6.5))
                                    .rounded(px(4.5))
                                    .bg(if is_dark {
                                        Hsla::white().opacity(0.14)
                                    } else {
                                        Hsla::white()
                                    })
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("ACP"),
                            )
                            .child(
                                div()
                                    .id("agent-switch-cli")
                                    .cursor_pointer()
                                    .h(px(18.0))
                                    .px(px(6.5))
                                    .rounded(px(4.5))
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.emit(AgentPaneEvent::SwitchToCli {
                                            pane_id: this.pane_id,
                                            session_id: this.session_id(),
                                        });
                                    }))
                                    .child("CLI"),
                            ),
                    ),
            )
            .into_any_element()
    }

    // ── Clean Dot-Matrix Welcome Hero Floating Over the Animated Pixel Field ──

    fn render_hero_stage(
        &self,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let hero_style = settings.agent_hero_style;
        let col_max_w = settings.agent_transcript_width.max_width_px().unwrap_or(920.0);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(28.0))
            .pb(px(36.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(col_max_w.min(720.0)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(18.0))
                    .when(hero_style == AgentHeroStyle::DotMatrixCards, |el| {
                        el.child(
                            div()
                                .pb(px(2.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(12.0))
                                .child(render_dot_matrix_wordmark(
                                    "TermEmu",
                                    self.anim_phase,
                                    tokens,
                                ))
                                .child(
                                    div()
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text.opacity(0.88))
                                        .child("What would you like to work on today?"),
                                ),
                        )
                    })
                    .when(hero_style == AgentHeroStyle::EditorialMinimal, |el| {
                        let repo_label = self
                            .cwd
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("workspace")
                            .to_string();
                        el.child(
                            div()
                                .pb(px(4.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(19.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .child("What would you like to build?"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(11.5))
                                        .text_color(tokens.text_muted)
                                        .child(Icon::new(IconName::Folder).size(px(11.5)))
                                        .child(repo_label)
                                        .when_some(self.git_branch.clone(), |r, b| {
                                            r.child(Icon::new(IconName::GitBranch).size(px(11.0)))
                                                .child(b)
                                        }),
                                ),
                        )
                    })
                    .when_some(self.start_error.clone(), |el, err| {
                        el.child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(10.0))
                                .bg(rgb_hex(0xEF4444).opacity(0.14))
                                .border_1()
                                .border_color(rgb_hex(0xEF4444).opacity(0.36))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .text_size(px(11.5))
                                .text_color(tokens.text)
                                .child(err)
                                .child(
                                    Button::new("agent-retry-start")
                                        .label("Retry")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.restart_session(cx);
                                        })),
                                ),
                        )
                    })
                    // Sleek integrated Sailry × TermEmu composer floating cleanly over the animated pixel field
                    .child(self.render_composer_dock(tokens, true, window, cx)),
            )
            .into_any_element()
    }

    // ── Editorial Transcript (Reader | Spine | Console + Folded Work + Windowed Turns + Positional User Jump Rail) ───

    fn render_transcript(
        &mut self,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let group_reads = settings.agent_group_file_reads;
        let show_rail = settings.agent_show_prompt_rail;
        let chat_style = settings.agent_chat_style;
        let fold_work = settings.agent_fold_work;
        let fold_finished = settings.agent_fold_finished_work;
        let col_max_w = settings.agent_transcript_width.max_width_px();
        let item_gap = settings.agent_density.item_gap_px();
        let base_visible_turns = settings.agent_visible_turns.clamp(2, 100) as usize;
        let max_visible_turns = base_visible_turns.saturating_add(self.extra_visible_turns);
        // Detect explicit scrollbar-thumb drags up or back to bottom without losing auto-follow
        // when streaming content grows or collapses.
        let cur_top = (-f32::from(self.transcript_scroll.offset().y)).max(0.0);
        let cur_max = f32::from(self.transcript_scroll.max_offset().y).abs();
        if self.auto_follow
            && self.last_scroll_max_y > 4.0
            && cur_max >= self.last_scroll_max_y - 2.0
            && cur_top + 6.0 < self.last_scroll_top
        {
            self.auto_follow = false;
        } else if !self.auto_follow
            && self.pending_scroll_to_user_turn.is_none()
            && cur_max > 4.0
            && cur_top > self.last_scroll_top + 4.0
            && (cur_max - cur_top) <= 10.0
        {
            self.auto_follow = true;
            self.pinned_start_turn = None;
            self.active_rail_turn = None;
        }
        self.last_scroll_top = cur_top;
        self.last_scroll_max_y = cur_max;

        let show_jump = self.show_jump_to_latest();

        let items = &self.snapshot.items;

        // Locate every User Message boundary so we can:
        // 1. Cap rendered DOM turns to `max_visible_turns` (keeps long chats buttery fast!)
        // 2. Space each `-` dash in the right sidebar POSITIONALLY where each chat lives!
        let mut user_turns: Vec<(usize, String)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let AgentTranscriptItem::User { text, .. } = item {
                user_turns.push((i, text.clone()));
            }
        }
        let total_turns = user_turns.len();
        let default_hidden = total_turns.saturating_sub(max_visible_turns);
        // Original TermEmu `TranscriptWindow` pinning: while scrolled up reading history,
        // keep the oldest rendered turn pinned so incoming turns never shift the viewport.
        let hidden_turns = if !self.auto_follow {
            let pinned = *self.pinned_start_turn.get_or_insert(default_hidden);
            pinned.min(total_turns.saturating_sub(1))
        } else {
            self.pinned_start_turn = None;
            default_hidden
        };
        let render_start_idx = if hidden_turns > 0 {
            user_turns[hidden_turns].0
        } else {
            0
        };

        // Compute weighted visual positions (0.0..=1.0) across the conversation for every user message
        let mut turn_weights: Vec<f32> = Vec::with_capacity(total_turns);
        for (ti, &(start_i, _)) in user_turns.iter().enumerate() {
            let end_i = user_turns
                .get(ti + 1)
                .map(|(nxt, _)| *nxt)
                .unwrap_or(items.len());
            let mut w = 1.0_f32;
            for it in &items[start_i..end_i] {
                w += match it {
                    AgentTranscriptItem::User { text, .. } => {
                        1.0 + (text.len() as f32 / 140.0).min(3.0)
                    }
                    AgentTranscriptItem::Assistant { text, .. } => {
                        1.8 + (text.len() as f32 / 160.0).min(8.0)
                    }
                    AgentTranscriptItem::Tool(_) => 0.9,
                    AgentTranscriptItem::Thinking { .. } => 0.8,
                    _ => 0.6,
                };
            }
            turn_weights.push(w);
        }
        let total_weight: f32 = turn_weights.iter().sum::<f32>().max(1.0);
        let mut user_positions: Vec<f32> = Vec::with_capacity(total_turns);
        let mut acc_w = 0.0_f32;
        for (ti, &w) in turn_weights.iter().enumerate() {
            let raw_pos = if total_turns <= 1 {
                0.04
            } else {
                (acc_w / total_weight).clamp(0.02, 0.95)
            };
            let pos = if ti > 0 {
                raw_pos.max((user_positions[ti - 1] + 0.024).min(0.96))
            } else {
                raw_pos
            };
            user_positions.push(pos);
            acc_w += w;
        }

        // Build direct-child transcript blocks (each wrapped in centered width column so
        // `ScrollHandle::scroll_to_item(block_idx)` maps 1-to-1 to the exact DOM child!)
        let mut blocks: Vec<AnyElement> = Vec::new();
        let mut user_turn_block_indices: HashMap<usize, usize> = HashMap::new();

        let push_centered_block = |blocks: &mut Vec<AnyElement>, el: AnyElement| -> usize {
            let idx = blocks.len();
            blocks.push(
                div()
                    .w_full()
                    .px(px(24.0))
                    .pb(px(item_gap))
                    .child(
                        div()
                            .w_full()
                            .when_some(col_max_w, |d, mw| d.max_w(px(mw)))
                            .mx_auto()
                            .child(el),
                    )
                    .into_any_element(),
            );
            idx
        };

        // Top banner when earlier chats are folded out of the DOM for 120Hz performance
        if hidden_turns > 0 {
            let is_dark = tokens.is_dark;
            let hover_bg = if is_dark {
                Hsla::white().opacity(0.08)
            } else {
                Hsla::black().opacity(0.06)
            };
            let banner = div()
                .id("agent-hidden-turns-banner")
                .mt(px(4.0))
                .px(px(11.0))
                .py(px(6.5))
                .rounded(px(9.0))
                .bg(if is_dark {
                    Hsla::white().opacity(0.04)
                } else {
                    Hsla::black().opacity(0.035)
                })
                .border_1()
                .border_color(if is_dark {
                    Hsla::white().opacity(0.08)
                } else {
                    Hsla::black().opacity(0.08)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.2))
                        .text_color(tokens.text_muted)
                        .child(
                            Icon::new(IconName::Clock)
                                .size(px(11.5))
                                .text_color(tokens.text_faint),
                        )
                        .child(format!(
                            "{hidden_turns} earlier chat{} collapsed for performance",
                            if hidden_turns == 1 { "" } else { "s" }
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id("agent-show-more-turns")
                                .cursor_pointer()
                                .px(px(7.5))
                                .py(px(2.5))
                                .rounded(px(5.5))
                                .bg(hover_bg.opacity(0.75))
                                .hover(move |s| s.bg(hover_bg))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.extra_visible_turns =
                                        this.extra_visible_turns.saturating_add(10);
                                    cx.notify();
                                }))
                                .child("Show 10 more"),
                        )
                        .child(
                            div()
                                .id("agent-show-all-turns")
                                .cursor_pointer()
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(5.5))
                                .hover(move |s| s.bg(hover_bg))
                                .text_size(px(10.5))
                                .text_color(rgb_hex(0x8AC5BD))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.extra_visible_turns =
                                        total_turns.saturating_sub(base_visible_turns);
                                    cx.notify();
                                }))
                                .child("Show all"),
                        ),
                )
                .into_any_element();
            push_centered_block(&mut blocks, banner);
        }

        let wrap_for_chat_style = |el: AnyElement, dot_color: Hsla, is_user: bool| -> AnyElement {
            match chat_style {
                AgentChatStyle::Reader => el,
                AgentChatStyle::Spine => div()
                    .relative()
                    .pl(px(18.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(3.0))
                            .top(px(if is_user { 14.0 } else { 7.0 }))
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded_full()
                            .bg(dot_color.opacity(0.85)),
                    )
                    .child(el)
                    .into_any_element(),
                AgentChatStyle::Console => div()
                    .font_family(tokens.ui_mono.clone())
                    .child(el)
                    .into_any_element(),
            }
        };

        let mut cur_user_turn_idx = hidden_turns;
        let mut idx = render_start_idx;
        while idx < items.len() {
            // Optional "Worked for Ns" work-group folding (matches Screenshot 11.32.52 & 11.33.18 PM!)
            if fold_work && is_foldable_work_item(&items[idx]) {
                let start = idx;
                while idx < items.len() && is_foldable_work_item(&items[idx]) {
                    idx += 1;
                }
                let run = &items[start..idx];
                if run.len() >= 2 {
                    let has_running = run.iter().any(|it| {
                        matches!(it, AgentTranscriptItem::Tool(t) if t.status == AgentToolStatus::Running)
                    });
                    let has_following_final = items[idx..].iter().any(|it| {
                        matches!(
                            it,
                            AgentTranscriptItem::Assistant { .. } | AgentTranscriptItem::User { .. }
                        )
                    }) || !self.snapshot.status.is_busy();
                    let is_finished = !has_running && has_following_final;
                    let group_el = self.render_folded_work_group(
                        start,
                        run,
                        is_finished,
                        fold_finished,
                        group_reads,
                        tokens,
                        window,
                        cx,
                    );
                    let dot = if has_running {
                        rgb_hex(0xE8B968)
                    } else {
                        rgb_hex(0x8AC5BD)
                    };
                    push_centered_block(&mut blocks, wrap_for_chat_style(group_el, dot, false));
                    continue;
                }
                idx = start;
            }

            if group_reads
                && let AgentTranscriptItem::Tool(tc) = &items[idx]
                && tc.category == AgentToolCategory::Read
                && tc.status == AgentToolStatus::Completed
            {
                let start = idx;
                while idx < items.len() {
                    if let AgentTranscriptItem::Tool(t) = &items[idx]
                        && t.category == AgentToolCategory::Read
                        && t.status == AgentToolStatus::Completed
                    {
                        idx += 1;
                    } else {
                        break;
                    }
                }
                let run: Vec<&AgentToolCall> = items[start..idx]
                    .iter()
                    .filter_map(|it| match it {
                        AgentTranscriptItem::Tool(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                if run.len() >= 2 {
                    let el = self.render_grouped_reads(&run, tokens, window, cx);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, rgb_hex(0x8AC5BD), false),
                    );
                } else if let Some(single) = run.first() {
                    let el = self.render_tool_item(single, tokens, window, cx);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, tool_category_visual(single.category).1, false),
                    );
                }
                continue;
            }

            match &items[idx] {
                AgentTranscriptItem::User { id, text, .. } => {
                    let el = self.render_user_bubble(id, text, tokens, cx);
                    let b_idx = push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, tokens.accent, true),
                    );
                    user_turn_block_indices.insert(cur_user_turn_idx, b_idx);
                    cur_user_turn_idx += 1;
                }
                AgentTranscriptItem::Thinking { id, text, collapsed } => {
                    let el = self.render_thinking_narrative(id, text, *collapsed, tokens, cx);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, rgb_hex(0xD4A263), false),
                    );
                }
                AgentTranscriptItem::Assistant { id, text } => {
                    let el = self.render_assistant_editorial(id, text, tokens, cx);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, rgb_hex(0x5EB878), false),
                    );
                }
                AgentTranscriptItem::Tool(tc) => {
                    let el = self.render_tool_item(tc, tokens, window, cx);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(el, tool_category_visual(tc.category).1, false),
                    );
                }
                AgentTranscriptItem::Permission(p) => {
                    // Unresolved approvals render in the dedicated oldest-first approval queue
                    // docked above the composer so bursts never bury the conversation.
                    if p.resolved.is_some() {
                        let el = self.render_permission_callout(p, tokens, cx);
                        push_centered_block(
                            &mut blocks,
                            wrap_for_chat_style(el, rgb_hex(0xEAB308), false),
                        );
                    }
                }
                AgentTranscriptItem::Elicitation(e) => {
                    if e.resolved.is_some() {
                        let el = self.render_elicitation_callout(e, tokens, cx);
                        push_centered_block(
                            &mut blocks,
                            wrap_for_chat_style(el, rgb_hex(0x60A5FA), false),
                        );
                    }
                }
                AgentTranscriptItem::Notice { id, text, is_error } => {
                    let el = self.render_notice_pill(id, text, *is_error, tokens);
                    push_centered_block(
                        &mut blocks,
                        wrap_for_chat_style(
                            el,
                            if *is_error {
                                rgb_hex(0xF27983)
                            } else {
                                tokens.text_faint
                            },
                            false,
                        ),
                    );
                }
            }
            idx += 1;
        }
        // Bottom breathing pad
        blocks.push(div().w_full().h(px(14.0)).into_any_element());

        // Fulfill any deferred jump to an older turn that was just revealed; otherwise lock to
        // the bottom on EVERY frame while `auto_follow` is true so newly generated tokens,
        // expanded markdown, or resized panes are ALWAYS followed until the user scrolls up!
        if let Some(target_turn) = self.pending_scroll_to_user_turn.take()
            && let Some(&b_idx) = user_turn_block_indices.get(&target_turn)
        {
            self.auto_follow = false;
            self.force_scroll_to_bottom = false;
            self.transcript_scroll.scroll_to_item(b_idx);
        } else if self.auto_follow || self.force_scroll_to_bottom {
            self.transcript_scroll.scroll_to_bottom();
            self.force_scroll_to_bottom = false;
        }

        let pane_key = self.pane_id.0.as_u128() as u64;
        let jump_pres = sample_presence(
            ("agent-jump-latest-pres", pane_key),
            show_jump,
            popover_transition(),
            window,
            cx,
        );
        let jump_t = jump_pres.progress.clamp(0.0, 1.0);

        // Pre-sample smooth spring widths for every positional prompt-rail tick
        let active_turn = self
            .active_rail_turn
            .unwrap_or_else(|| total_turns.saturating_sub(1));
        let rail_widths: Vec<f32> = if show_rail && !user_turns.is_empty() {
            (0..total_turns)
                .map(|ti| {
                    spring_f32(
                        (
                            "agent-rail-w",
                            pane_key.wrapping_mul(31).wrapping_add(ti as u64),
                        ),
                        if ti == active_turn { 14.0 } else { 9.0 },
                        nav_spring(),
                        window,
                        cx,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id(("agent-scroll", self.pane_id.0.as_u128() as usize))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.transcript_scroll)
                    .on_scroll(cx.listener(Self::handle_transcript_scroll))
                    .pt(px(14.0))
                    .flex()
                    .flex_col()
                    .children(blocks),
            )
            .vertical_scrollbar(&self.transcript_scroll)
            // Floating `Jump to latest` pill smoothly emerges when scrolled up and glides down on return
            .when(jump_pres.should_render(), |el| {
                el.child(
                    div()
                        .id("agent-jump-latest")
                        .cursor_pointer()
                        .absolute()
                        .right(px(28.0))
                        .bottom(px(12.0 - (1.0 - jump_t) * 10.0))
                        .opacity(jump_t)
                        .h(px(28.0))
                        .px(px(11.0))
                        .rounded_full()
                        .bg(cx.theme().popover)
                        .border_1()
                        .border_color(tokens.border_strong)
                        .shadow(popover_shadows(tokens.is_dark))
                        .hover(|s| s.border_color(rgb_hex(0x8AC5BD).opacity(0.65)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.2))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.jump_to_latest(cx);
                        }))
                        .child(
                            Icon::new(IconName::ArrowDown)
                                .size(px(11.5))
                                .text_color(rgb_hex(0x8AC5BD)),
                        )
                        .child("Jump to latest"),
                )
            })
            // Positional Right-Edge User-Message Sidebar: each `-` represents ONE user message,
            // spaced positionally matching where that chat lives vertically; hover previews `#N · text`, click jumps!
            .when(show_rail && !user_turns.is_empty(), |el| {
                let is_dark = tokens.is_dark;
                el.child(
                    div()
                        .absolute()
                        .right(px(4.0))
                        .top(px(20.0))
                        .bottom(px(20.0))
                        .w(px(22.0))
                        .children(user_turns.into_iter().enumerate().map(|(ti, (_, text))| {
                            let pos_frac = user_positions.get(ti).copied().unwrap_or(0.05);
                            let is_active = ti == active_turn;
                            let tick_w = rail_widths.get(ti).copied().unwrap_or(9.0);
                            let is_hidden = ti < hidden_turns;
                            let maybe_block_idx = user_turn_block_indices.get(&ti).copied();
                            let bar_c = if is_active {
                                rgb_hex(0xE8B968)
                            } else if is_hidden {
                                if is_dark {
                                    Hsla::white().opacity(0.22)
                                } else {
                                    Hsla::black().opacity(0.22)
                                }
                            } else if is_dark {
                                Hsla::white().opacity(0.50)
                            } else {
                                Hsla::black().opacity(0.45)
                            };
                            let snippet: String = text
                                .lines()
                                .next()
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .take(56)
                                .collect();
                            let tip = if snippet.is_empty() {
                                format!("Chat #{}", ti + 1)
                            } else {
                                format!("#{} · {snippet}", ti + 1)
                            };

                            div()
                                .id(("user-jump-tick", ti))
                                .cursor_pointer()
                                .absolute()
                                .right_0()
                                .top(relative(pos_frac))
                                .w(px(22.0))
                                .h(px(11.0))
                                .flex()
                                .items_center()
                                .justify_end()
                                .pr(px(3.0))
                                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.auto_follow = false;
                                    this.force_scroll_to_bottom = false;
                                    this.active_rail_turn = Some(ti);
                                    if let Some(b_idx) = maybe_block_idx {
                                        this.transcript_scroll.scroll_to_item(b_idx);
                                    } else {
                                        // Reveal hidden older turns up through `ti` and jump on next frame!
                                        let needed_total = total_turns.saturating_sub(ti);
                                        let needed_extra =
                                            needed_total.saturating_sub(base_visible_turns);
                                        this.extra_visible_turns =
                                            this.extra_visible_turns.max(needed_extra);
                                        this.pinned_start_turn = Some(ti);
                                        this.pending_scroll_to_user_turn = Some(ti);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w(px(tick_w))
                                        .h(px(if is_active { 2.5 } else { 2.0 }))
                                        .rounded_full()
                                        .bg(bar_c)
                                        .hover(|s| {
                                            s.w(px(15.0))
                                                .h(px(2.5))
                                                .bg(rgb_hex(0x8AC5BD))
                                        }),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    /// Reference Screenshot 11.32.52 / 11.33.18 PM `"Worked for 57.0s >"` foldable work cluster
    /// with distinct tool icons (`🧠 📄 🖥 +4`) — expands/collapses cleanly in place with ZERO scroll jump!
    #[allow(clippy::too_many_arguments)]
    fn render_folded_work_group(
        &self,
        start_idx: usize,
        run: &[AgentTranscriptItem],
        is_finished: bool,
        fold_finished: bool,
        group_reads: bool,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_key = match run.first() {
            Some(AgentTranscriptItem::Thinking { id, .. }) => format!("wg-{id}"),
            Some(AgentTranscriptItem::Tool(tc)) => format!("wg-{}", tc.call_id),
            _ => format!("wg-{start_idx}"),
        };

        let default_open = !(is_finished && fold_finished);
        let is_open = if default_open {
            !self.collapsed_work_groups.contains(&group_key)
        } else {
            self.expanded_work_groups.contains(&group_key)
        };

        let mut total_ms: u64 = 0;
        let mut tool_count = 0usize;
        let mut has_thinking = false;
        let mut has_running = false;
        let mut icons: Vec<(IconName, Hsla)> = Vec::new();
        for it in run {
            match it {
                AgentTranscriptItem::Thinking { .. } => {
                    if !has_thinking {
                        has_thinking = true;
                        icons.push((IconName::Brain, rgb_hex(0xD4A263)));
                    }
                }
                AgentTranscriptItem::Tool(tc) => {
                    tool_count += 1;
                    if let Some(d) = tc.duration_ms {
                        total_ms += d;
                    }
                    if tc.status == AgentToolStatus::Running {
                        has_running = true;
                    }
                    let vis = tool_category_visual(tc.category);
                    if !icons.iter().any(|(ic, _)| *ic == vis.0) && icons.len() < 4 {
                        icons.push(vis);
                    }
                }
                _ => {}
            }
        }
        let extra_steps = run.len().saturating_sub(icons.len());
        let heading = if has_running {
            format!("Working · {} steps", run.len())
        } else if total_ms >= 300 {
            format!("Worked for {}", format_duration_ms(total_ms))
        } else if tool_count > 0 {
            format!(
                "Worked · {} tool{}",
                tool_count,
                if tool_count == 1 { "" } else { "s" }
            )
        } else {
            format!("Worked · {} steps", run.len())
        };

        let key_click = group_key.clone();
        let revealed_body = smooth_reveal(
            SharedString::from(format!("work-grp-reveal-{group_key}")),
            is_open,
            window,
            cx,
            |window, cx| {
                let mut inner_steps: Vec<AnyElement> = Vec::new();
                let mut i = 0;
                while i < run.len() {
                    if group_reads
                        && let AgentTranscriptItem::Tool(tc) = &run[i]
                        && tc.category == AgentToolCategory::Read
                        && tc.status == AgentToolStatus::Completed
                    {
                        let s = i;
                        while i < run.len() {
                            if let AgentTranscriptItem::Tool(t) = &run[i]
                                && t.category == AgentToolCategory::Read
                                && t.status == AgentToolStatus::Completed
                            {
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        let reads: Vec<&AgentToolCall> = run[s..i]
                            .iter()
                            .filter_map(|it| match it {
                                AgentTranscriptItem::Tool(t) => Some(t),
                                _ => None,
                            })
                            .collect();
                        if reads.len() >= 2 {
                            inner_steps.push(self.render_grouped_reads(&reads, tokens, window, cx));
                        } else if let Some(single) = reads.first() {
                            inner_steps.push(self.render_tool_item(single, tokens, window, cx));
                        }
                        continue;
                    }
                    match &run[i] {
                        AgentTranscriptItem::Thinking { id, text, collapsed } => {
                            inner_steps.push(self.render_thinking_narrative(
                                id, text, *collapsed, tokens, cx,
                            ));
                        }
                        AgentTranscriptItem::Tool(tc) => {
                            inner_steps.push(self.render_tool_item(tc, tokens, window, cx));
                        }
                        _ => {}
                    }
                    i += 1;
                }
                div()
                    .pl(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .children(inner_steps)
                    .into_any_element()
            },
        );

        div()
            .id(SharedString::from(format!("work-grp-{group_key}")))
            .py(px(2.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .id(SharedString::from(format!("work-grp-hdr-{group_key}")))
                    .cursor_pointer()
                    .py(px(2.5))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.2))
                    .text_color(tokens.text_muted)
                    .hover(|s| s.text_color(tokens.text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if default_open {
                            if !this.collapsed_work_groups.remove(&key_click) {
                                this.collapsed_work_groups.insert(key_click.clone());
                            }
                        } else if !this.expanded_work_groups.remove(&key_click) {
                            this.expanded_work_groups.insert(key_click.clone());
                        }
                        cx.notify();
                    }))
                    .when(has_running, |el| el.child(render_working_ring(self.anim_phase, 12.0)))
                    .child(div().font_weight(FontWeight::MEDIUM).child(heading))
                    // Distinct Lucide tool icon strip (`🧠 📄 🖥 +4` like Screenshot 11.33.18 PM!)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .children(icons.into_iter().map(|(ic, col)| {
                                Icon::new(ic).size(px(11.5)).text_color(col.opacity(0.85))
                            }))
                            .when(extra_steps > 0, |el| {
                                el.child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_color(tokens.text_faint)
                                        .child(format!("+{extra_steps}")),
                                )
                            }),
                    )
                    .child(
                        Icon::new(if is_open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(11.0))
                        .text_color(tokens.text_faint),
                    ),
            )
            .when_some(revealed_body, |el, body| el.child(body))
            .into_any_element()
    }

    /// Original TermEmu quiet inline Todo trigger (`render_composer_todo_button`):
    /// sits right-aligned on the slim status row above the composer (no heavy full-width box!),
    /// showing a 14×14 emerald progress ring, truncated active/next task label, `done/total`,
    /// and an up/down chevron. Clicking toggles the right-anchored `Tasks` popover above it.
    fn render_composer_todo_button(
        &self,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let plan = &self.snapshot.plan;
        let total = plan.len();
        let completed = plan.iter().filter(|p| p.is_completed()).count();
        let skipped = plan.iter().filter(|p| p.is_skipped()).count();
        let active_step = plan.iter().find(|p| p.is_in_progress());
        let next_pending = plan.iter().find(|p| !p.is_completed() && !p.is_skipped());
        let all_done = total > 0 && completed + skipped == total && completed > 0;
        let ratio = (completed as f32 / total.max(1) as f32).clamp(0.0, 1.0);
        let smooth_ratio = spring_f32(
            ("agent-todo-ratio", self.pane_id.0.as_u128() as u64),
            ratio,
            progress_spring(),
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let is_open = self.overlay == ActiveOverlay::TodoPane;

        let done_col = if is_dark {
            rgb_hex(0x67DF9F)
        } else {
            rgb_hex(0x16A34A)
        };
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.06)
        };

        let preview_label = if let Some(step) = active_step {
            step.phase_and_label().1.to_string()
        } else if all_done && skipped > 0 {
            format!("{completed} completed, {skipped} skipped")
        } else if all_done {
            "All tasks completed".to_string()
        } else if let Some(step) = next_pending {
            step.phase_and_label().1.to_string()
        } else {
            "Tasks".to_string()
        };

        let action = if is_open { "Close tasks" } else { "View tasks" };
        let tooltip = format!("{action} · {preview_label}");

        div()
            .id("composer-todo-trigger")
            .min_w_0()
            .max_w_full()
            .h(px(28.0))
            .px(px(6.0))
            .rounded(px(6.0))
            .when(is_open, |el| el.bg(hover_bg))
            .when(!is_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.0))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlay = if this.overlay == ActiveOverlay::TodoPane {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::TodoPane
                };
                cx.notify();
            }))
            .child(render_progress_ring(
                smooth_ratio,
                14.0,
                2.0,
                done_col,
                done_col.opacity(0.24),
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.2))
                    .text_color(if active_step.is_some() {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .child(preview_label),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if all_done {
                        done_col
                    } else {
                        tokens.text_muted
                    })
                    .child(format!("{completed}/{total}")),
            )
            .child(
                Icon::new(if is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronUp
                })
                .size(px(12.0))
                .text_color(tokens.text_faint),
            )
            .into_any_element()
    }

    /// Original TermEmu right-anchored `Tasks` popover (`render_composer_todo_popover`):
    /// compact warm matte card (`w: 420px`, `rounded(14px)`), quiet single-line header
    /// (`[ring] Tasks  done/total  ×`), scrollable phase-grouped rows, violet bullseye dot
    /// for `in_progress`, solid emerald check circle + strikethrough for `completed`, hollow
    /// circle for `pending`, and minus + strikethrough for `skipped`/`abandoned`.
    fn render_todo_pane_popover(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let plan = &self.snapshot.plan;
        let total = plan.len();
        let completed = plan.iter().filter(|p| p.is_completed()).count();
        let skipped = plan.iter().filter(|p| p.is_skipped()).count();
        let all_done = total > 0 && completed + skipped == total && completed > 0;
        let done_ratio = (completed as f32 / total.max(1) as f32).clamp(0.0, 1.0);
        let smooth_done_ratio = spring_f32(
            ("agent-todo-pop-ratio", self.pane_id.0.as_u128() as u64),
            done_ratio,
            progress_spring(),
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let active_accent = if is_dark {
            rgb_hex(0x8B7CF6)
        } else {
            tokens.accent
        };
        let active_text_col = if is_dark {
            rgb_hex(0xE6E9EF)
        } else {
            tokens.text
        };
        let muted_text_col = tokens.text_muted;
        let faint_col = if is_dark {
            rgb_hex(0x99948C)
        } else {
            tokens.text_faint
        };
        let done_col = if is_dark {
            rgb_hex(0x67DF9F)
        } else {
            rgb_hex(0x16A34A)
        };
        let card_bg = if is_dark {
            rgb_hex(0x232220)
        } else {
            cx.theme().popover
        };
        let border_subtle = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.09)
        };

        let mut body_rows: Vec<AnyElement> = Vec::with_capacity(plan.len() + 4);
        let mut last_phase: Option<String> = None;

        for (idx, entry) in plan.iter().enumerate() {
            let (phase, label) = entry.phase_and_label();
            if let Some(ph) = phase
                && last_phase.as_deref() != Some(ph)
            {
                last_phase = Some(ph.to_string());
                body_rows.push(
                    div()
                        .w_full()
                        .pt(if body_rows.is_empty() { px(2.0) } else { px(8.0) })
                        .pb(px(2.0))
                        .px(px(6.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(faint_col)
                        .child(ph.to_uppercase())
                        .into_any_element(),
                );
            }

            let is_done = entry.is_completed();
            let is_active = entry.is_in_progress();
            let is_skip = entry.is_skipped();

            let icon_el: AnyElement = if is_active {
                div()
                    .w(px(13.0))
                    .h(px(13.0))
                    .rounded_full()
                    .border_1()
                    .border_color(active_accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(active_accent))
                    .into_any_element()
            } else if is_done {
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded_full()
                    .bg(done_col)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::Check)
                            .size(px(10.0))
                            .text_color(if is_dark {
                                rgb_hex(0x161614)
                            } else {
                                Hsla::white()
                            }),
                    )
                    .into_any_element()
            } else if is_skip {
                Icon::new(IconName::Minus)
                    .size(px(11.0))
                    .text_color(faint_col)
                    .into_any_element()
            } else {
                div()
                    .w(px(13.0))
                    .h(px(13.0))
                    .rounded_full()
                    .border_1()
                    .border_color(faint_col)
                    .into_any_element()
            };

            let fg = if is_active {
                active_text_col
            } else if is_done {
                muted_text_col.opacity(0.82)
            } else if is_skip {
                faint_col
            } else {
                muted_text_col
            };

            body_rows.push(
                div()
                    .id(SharedString::from(format!("todo-row-{}-{idx}", entry.id)))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .when(is_active, |row| row.bg(active_accent.opacity(0.10)))
                    .flex()
                    .items_start()
                    .gap(px(9.0))
                    .child(
                        div()
                            .w(px(15.0))
                            .h(px(15.0))
                            .mt(px(1.5))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_el),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .line_height(px(18.0))
                                    .when(is_active, |d| d.font_weight(FontWeight::MEDIUM))
                                    .when(is_done || is_skip, |d| d.line_through())
                                    .text_color(fg)
                                    .child(label.to_string()),
                            )
                            .when_some(entry.notes.clone(), |d, note| {
                                d.child(
                                    div()
                                        .text_size(px(10.8))
                                        .line_height(px(15.0))
                                        .text_color(faint_col)
                                        .child(note),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }

        let col_max_w = cx
            .global::<AppThemeState>()
            .settings
            .agent_transcript_width
            .max_width_px();

        let card = div()
            .id("agent-todo-pane-popover")
            .w(px(420.0))
            .rounded(px(14.0))
            .bg(card_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(9.0))
                    .border_b_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(render_progress_ring(
                        smooth_done_ratio,
                        14.0,
                        2.0,
                        done_col,
                        done_col.opacity(0.24),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(active_text_col)
                            .child("Tasks"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .text_color(if all_done { done_col } else { muted_text_col })
                            .child(format!("{completed}/{total}")),
                    )
                    .child(
                        Button::new("todo-pane-close")
                            .icon(IconName::X)
                            .ghost()
                            .xsmall()
                            .tooltip("Close tasks (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("todo-pane-list")
                    .w_full()
                    .max_h(px(320.0))
                    .overflow_y_scrollbar()
                    .px(px(6.0))
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .children(body_rows),
            );

        div()
            .absolute()
            .bottom(px(174.0 - (1.0 - open_t) * 10.0))
            .left_0()
            .right_0()
            .px(px(22.0))
            .opacity(open_t)
            .child(
                div()
                    .w_full()
                    .when_some(col_max_w, |d, mw| d.max_w(px(mw)))
                    .mx_auto()
                    .flex()
                    .justify_end()
                    .child(card),
            )
            .into_any_element()
    }

    fn render_user_bubble(
        &self,
        id: &str,
        text: &str,
        tokens: &ThemeTokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        let settings = &cx.global::<AppThemeState>().settings;
        let font_sz = settings.agent_font_size;
        let line_h = font_sz * 1.48;
        let style = settings.agent_user_bubble_style;
        let bg = if tokens.is_dark {
            Hsla::white().opacity(0.065)
        } else {
            Hsla::black().opacity(0.055)
        };
        let border = if tokens.is_dark {
            Hsla::white().opacity(0.10)
        } else {
            Hsla::black().opacity(0.10)
        };

        match style {
            AgentUserBubbleStyle::RightPill => div()
                .id(SharedString::from(format!("u-{id}")))
                .mt(px(6.0))
                .w_full()
                .flex()
                .justify_end()
                .child(
                    div()
                        .min_w_0()
                        .max_w(relative(0.88))
                        .px(px(14.0))
                        .py(px(8.5))
                        .rounded(px(13.0))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(font_sz))
                        .line_height(px(line_h))
                        .text_color(tokens.text)
                        .child(text.to_string()),
                )
                .into_any_element(),
            AgentUserBubbleStyle::EditorialLeft => div()
                .id(SharedString::from(format!("u-{id}")))
                .mt(px(6.0))
                .w_full()
                .px(px(13.0))
                .py(px(8.5))
                .rounded(px(9.0))
                .bg(bg)
                .border_l_2()
                .border_color(rgb_hex(0x8AC5BD))
                .text_size(px(font_sz))
                .line_height(px(line_h))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child(text.to_string())
                .into_any_element(),
            AgentUserBubbleStyle::MinimalText => div()
                .id(SharedString::from(format!("u-{id}")))
                .mt(px(8.0))
                .w_full()
                .flex()
                .items_start()
                .gap(px(8.0))
                .text_size(px(font_sz))
                .line_height(px(line_h))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(13.0))
                        .mt(px(4.0))
                        .text_color(rgb_hex(0x8AC5BD)),
                )
                .child(div().flex_1().min_w_0().child(text.to_string()))
                .into_any_element(),
        }
    }

    /// Reference Screenshot 11.19.21 & 11.33.18 PM warm italic `Thought` / `Thinking…` narrative,
    /// honoring `agent_fold_thinking` and `agent_thought_lines` with zero scroll-yank on toggle!
    fn render_thinking_narrative(
        &self,
        id: &str,
        text: &str,
        collapsed: bool,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &cx.global::<AppThemeState>().settings;
        let fold_thinking = settings.agent_fold_thinking;
        let max_lines = settings.agent_thought_lines.clamp(1, 12) as usize;
        let font_sz = (settings.agent_font_size - 1.0).max(11.0);
        let ink = if tokens.is_dark {
            rgb_hex(0xADA8A2)
        } else {
            rgb_hex(0x5B554E)
        };
        let (visible_text, is_catching_up) = self.visible_stream_text(id, text);
        let (heading, body_raw) = split_thinking_heading(visible_text);
        let clean_text = strip_markdown_emphasis(&body_raw);
        let all_lines: Vec<&str> = clean_text.lines().collect();
        let line_count = all_lines.len().max(1);
        let effectively_folded = fold_thinking && collapsed;
        let truncated =
            effectively_folded && (line_count > max_lines || clean_text.len() > max_lines * 110);
        let preview: String = if truncated {
            let joined = all_lines
                .iter()
                .take(max_lines)
                .copied()
                .collect::<Vec<_>>()
                .join("\n");
            let max_chars = max_lines * 115;
            if joined.len() > max_chars {
                let cut = joined.floor_char_boundary(max_chars);
                format!("{}…", joined[..cut].trim_end())
            } else {
                format!("{}…", joined.trim_end())
            }
        } else {
            clean_text
        };
        let use_stream_fade = !truncated && (self.snapshot.status.is_busy() || is_catching_up);
        let header_label = match (heading, truncated, effectively_folded) {
            (Some(h), true, _) => format!("Thought · {h} ({line_count} lines)"),
            (Some(h), false, true) => format!("Thought · {h}"),
            (Some(h), false, false) => format!("Thinking · {h}"),
            (None, true, _) => format!("Thought ({line_count} lines)"),
            (None, false, true) => "Thought".to_string(),
            (None, false, false) => "Thinking…".to_string(),
        };
        let id_owned = id.to_string();

        div()
            .id(SharedString::from(format!("think-{id}")))
            .py(px(3.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id(SharedString::from(format!("think-toggle-{id}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(font_sz))
                    .italic()
                    .text_color(tokens.text_muted)
                    .hover(|s| s.text_color(tokens.text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) = &this.session {
                            sess.toggle_item_expanded(&id_owned);
                            this.poll_session(cx);
                        }
                    }))
                    .child(
                        Icon::new(IconName::Brain)
                            .size(px(12.5))
                            .text_color(rgb_hex(0xD4A263)),
                    )
                    .child(header_label)
                    .child(
                        Icon::new(if effectively_folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(11.0))
                        .text_color(tokens.text_faint),
                    ),
            )
            .child(
                div()
                    .pl(px(19.0))
                    .text_size(px(font_sz))
                    .line_height(px(font_sz * 1.52))
                    .italic()
                    .text_color(ink)
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("think-md-{id}")),
                            preview,
                        )
                        .stream_fade(use_stream_fade),
                    ),
            )
            .into_any_element()
    }

    fn render_assistant_editorial(
        &self,
        id: &str,
        text: &str,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_sz = cx.global::<AppThemeState>().settings.agent_font_size;
        let copy_key = format!("asst-{id}");
        let copied = self.is_copied(&copy_key);
        let text_for_copy = text.to_string();
        let (visible_text, is_catching_up) = self.visible_stream_text(id, text);
        let use_stream_fade = self.snapshot.status.is_busy() || is_catching_up;
        let weak_self = cx.entity().downgrade();
        let cwd_for_links = self.cwd.clone();

        div()
            .id(SharedString::from(format!("asst-{id}")))
            .py(px(2.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(font_sz))
                    .line_height(px(font_sz * 1.56))
                    .text_color(tokens.text)
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("md-{id}")),
                            visible_text.to_string(),
                        )
                        .selectable(true)
                        .stream_fade(use_stream_fade)
                        .on_link_click(move |url, _ev, _window, cx| {
                            let raw = url.as_ref().trim();
                            if raw.starts_with("http://") || raw.starts_with("https://") {
                                cx.open_url(raw);
                                return;
                            }
                            let resolved = resolve_agent_path(&cwd_for_links, raw);
                            if resolved.is_file() || resolved.is_dir() {
                                let _ = weak_self.update(cx, |_, cx| {
                                    cx.emit(AgentPaneEvent::OpenFile { path: resolved });
                                });
                            }
                        }),
                    ),
            )
            .when(text.trim().len() >= 12, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("asst-copy-{id}")))
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .hover(|s| {
                                    s.bg(if tokens.is_dark {
                                        Hsla::white().opacity(0.06)
                                    } else {
                                        Hsla::black().opacity(0.05)
                                    })
                                })
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(10.5))
                                .text_color(if copied {
                                    rgb_hex(0x5EB878)
                                } else {
                                    tokens.text_faint
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_with_feedback(
                                        copy_key.clone(),
                                        text_for_copy.clone(),
                                        cx,
                                    );
                                }))
                                .child(
                                    Icon::new(if copied {
                                        IconName::Check
                                    } else {
                                        IconName::Copy
                                    })
                                    .size(px(10.5)),
                                )
                                .child(if copied { "Copied" } else { "Copy" }),
                        ),
                )
            })
            .into_any_element()
    }

    /// Reference Screenshot 11.18.57 PM compact collapsed cluster (`⚙ 📄 +N`) expanding into clickable file rows.
    fn render_grouped_reads(
        &self,
        calls: &[&AgentToolCall],
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_key = calls
            .first()
            .map(|c| c.call_id.clone())
            .unwrap_or_default();
        let expanded = self.expanded_read_groups.contains(&group_key);
        let key_click = group_key.clone();

        let paths: Vec<(String, Option<(PathBuf, bool)>)> = calls
            .iter()
            .map(|tc| {
                let target = self.tool_preview_target(tc);
                let raw = tc.file_path.clone().unwrap_or_else(|| tc.title.clone());
                let rel = self.relative_display_path(&raw);
                (rel, target)
            })
            .collect();
        let dir_count = paths
            .iter()
            .filter(|(_, t)| t.as_ref().is_some_and(|(_, is_d)| *is_d))
            .count();
        let file_count = paths.len().saturating_sub(dir_count);
        let group_summary = match (file_count, dir_count) {
            (0, d) => format!("Read {d} folder{}", if d == 1 { "" } else { "s" }),
            (f, 0) => format!("Read {f} file{}", if f == 1 { "" } else { "s" }),
            (f, d) => format!(
                "Read {f} file{} & {d} folder{}",
                if f == 1 { "" } else { "s" },
                if d == 1 { "" } else { "s" }
            ),
        };
        let hover_bg = if tokens.is_dark {
            Hsla::white().opacity(0.06)
        } else {
            Hsla::black().opacity(0.05)
        };

        let revealed_paths = smooth_reveal(
            SharedString::from(format!("read-grp-reveal-{group_key}")),
            expanded,
            window,
            cx,
            |_window, cx| {
                div()
                    .pl(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(paths.into_iter().enumerate().map(|(i, (rel, target))| {
                        let is_dir = target.as_ref().is_some_and(|(_, d)| *d);
                        let path_for_click = target.map(|(p, _)| p);
                        div()
                            .id(SharedString::from(format!("read-grp-row-{group_key}-{i}")))
                            .when(path_for_click.is_some(), |r| {
                                r.cursor_pointer()
                                    .rounded(px(5.0))
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .hover(move |s| s.bg(hover_bg).text_color(tokens.text))
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.5))
                            .text_size(px(11.5))
                            .text_color(tokens.text_muted)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(p) = &path_for_click {
                                    cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                Icon::new(if is_dir {
                                    IconName::Folder
                                } else {
                                    IconName::FileText
                                })
                                .size(px(11.5))
                                .text_color(if is_dir {
                                    rgb_hex(0xE8B968)
                                } else {
                                    rgb_hex(0x8AC5BD).opacity(0.85)
                                }),
                            )
                            .child(div().font_family(tokens.ui_mono.clone()).child(rel))
                    }))
                    .into_any_element()
            },
        );

        div()
            .id(SharedString::from(format!("read-grp-{group_key}")))
            .py(px(1.5))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .id(SharedString::from(format!("read-grp-hdr-{group_key}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(tokens.text_muted)
                    .hover(|s| s.text_color(tokens.text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_read_groups.remove(&key_click) {
                            this.expanded_read_groups.insert(key_click.clone());
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::FileText).size(px(12.5)))
                    .child(group_summary)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_faint)
                            .child(format!("+{}", calls.len())),
                    ),
            )
            .when_some(revealed_paths, |el, body| el.child(body))
            .into_any_element()
    }

    // ── Tool Renderers matching Reference Screenshot 11.18.57 PM ─────────────

    fn render_tool_item(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tc.category {
            AgentToolCategory::Shell => self.render_shell_block(tc, tokens, cx),
            AgentToolCategory::Edit if tc.diff.is_some() => {
                self.render_diff_card(tc, tokens, window, cx)
            }
            AgentToolCategory::Subagent => self.render_subagent_inline_row(tc, tokens, cx),
            AgentToolCategory::Mcp => self.render_mcp_tool_row(tc, tokens, window, cx),
            AgentToolCategory::Web => self.render_web_tool_row(tc, tokens, window, cx),
            _ => self.render_borderless_tool_row(tc, tokens, window, cx),
        }
    }

    /// Reference Screenshot 11.18.57 PM Bash/Shell Block:
    /// - Completed & collapsed: clean single borderless row `[>_]  Read Sailry welcome.go...`
    /// - Running OR expanded: `[>_] **Bash** <summary>` above a dark rounded surface with
    ///   warm olive-yellow command, centered `Expand ⌄` divider, and streaming output below!
    fn render_shell_block(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let detailed_cards =
            cx.global::<AppThemeState>().settings.agent_tool_display == AgentToolDisplay::DetailedCards;
        let show_card = tc.status == AgentToolStatus::Running
            || tc.status == AgentToolStatus::Failed
            || tc.expanded
            || detailed_cards;
        let command_preview = extract_command_preview(&tc.input_json, &tc.title);
        let summary = tc
            .intent
            .clone()
            .unwrap_or_else(|| tc.title.clone());
        let call_id = tc.call_id.clone();

        if !show_card {
            return div()
                .id(SharedString::from(format!("sh-row-{}", tc.call_id)))
                .cursor_pointer()
                .py(px(1.5))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(px(12.2))
                .text_color(tokens.text_muted)
                .hover(|s| s.text_color(tokens.text))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(sess) = &this.session {
                        sess.toggle_item_expanded(&call_id);
                        this.poll_session(cx);
                    }
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::SquareTerminal)
                                .size(px(12.5))
                                .text_color(rgb_hex(0x8AC5BD)),
                        )
                        .child(div().min_w_0().truncate().child(summary)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(tc.duration_ms, |el, d| {
                            el.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .child(format_duration_ms(d)),
                            )
                        })
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(11.0))
                                .text_color(tokens.text_faint),
                        ),
                )
                .into_any_element();
        }

        let card_bg = if is_dark {
            rgb_hex(0x131416).opacity(0.84)
        } else {
            Hsla::black().opacity(0.045)
        };
        let border_c = if tc.status == AgentToolStatus::Failed {
            rgb_hex(0xEF6A70).opacity(0.45)
        } else if is_dark {
            Hsla::white().opacity(0.09)
        } else {
            Hsla::black().opacity(0.10)
        };
        let cmd_color = if is_dark {
            rgb_hex(0xC9C67F)
        } else {
            rgb_hex(0x5B5823)
        };

        let combined_out = if !tc.terminal_output.is_empty() {
            strip_ansi_basic(&tc.terminal_output)
        } else {
            strip_ansi_basic(&tc.output_text)
        };
        let lines: Vec<&str> = combined_out.lines().collect();
        let total_lines = lines.len();
        let max_lines = if tc.expanded { 80 } else { 10 };
        let display_out = if total_lines > max_lines {
            lines[total_lines.saturating_sub(max_lines)..].join("\n")
        } else {
            combined_out.clone()
        };
        let id2 = tc.call_id.clone();
        let copy_key = format!("sh-{}", tc.call_id);
        let copied = self.is_copied(&copy_key);
        let copy_payload = if combined_out.trim().is_empty() {
            command_preview.clone()
        } else {
            format!("$ {command_preview}\n{combined_out}")
        };

        div()
            .id(SharedString::from(format!("sh-card-{}", tc.call_id)))
            .flex()
            .flex_col()
            .gap(px(6.0))
            // Header row directly above the card (matching Screenshot 11.18.57 PM!)
            .child(
                div()
                    .id(SharedString::from(format!("sh-hdr-{}", tc.call_id)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) = &this.session {
                            sess.toggle_item_expanded(&call_id);
                            this.poll_session(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::SquareTerminal)
                                    .size(px(12.5))
                                    .text_color(if tc.status == AgentToolStatus::Running {
                                        rgb_hex(0xE8B968)
                                    } else if tc.status == AgentToolStatus::Failed {
                                        rgb_hex(0xF27983)
                                    } else {
                                        rgb_hex(0x8AC5BD)
                                    }),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Bash"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(tokens.text_muted)
                                    .child(summary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(tc.duration_ms, |el, d| {
                                el.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(format_duration_ms(d)),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("sh-copy-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .rounded(px(4.5))
                                    .hover(|s| {
                                        s.bg(if is_dark {
                                            Hsla::white().opacity(0.08)
                                        } else {
                                            Hsla::black().opacity(0.06)
                                        })
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .text_size(px(10.0))
                                    .text_color(if copied {
                                        rgb_hex(0x5EB878)
                                    } else {
                                        tokens.text_faint
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_feedback(
                                            copy_key.clone(),
                                            copy_payload.clone(),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        Icon::new(if copied {
                                            IconName::Check
                                        } else {
                                            IconName::Copy
                                        })
                                        .size(px(10.0)),
                                    )
                                    .child(if copied { "Copied" } else { "Copy" }),
                            ),
                    ),
            )
            // Rounded dark code/output frame
            .child(
                div()
                    .rounded(px(10.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(border_c)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(13.0))
                            .py(px(10.0))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.5))
                            .line_height(px(17.0))
                            .text_color(cmd_color)
                            .child(command_preview),
                    )
                    .when(!display_out.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .relative()
                                .border_t_1()
                                .border_color(border_c.opacity(0.65))
                                .child(
                                    div()
                                        .w_full()
                                        .pt(px(4.0))
                                        .flex()
                                        .justify_center()
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "sh-exp-{}",
                                                    tc.call_id
                                                )))
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(2.0))
                                                .rounded(px(5.0))
                                                .bg(if is_dark {
                                                    Hsla::white().opacity(0.06)
                                                } else {
                                                    Hsla::black().opacity(0.05)
                                                })
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_muted)
                                                .hover(|s| s.text_color(tokens.text))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        sess.toggle_item_expanded(&id2);
                                                        this.poll_session(cx);
                                                    }
                                                }))
                                                .child(if tc.expanded {
                                                    "Collapse"
                                                } else {
                                                    "Expand"
                                                })
                                                .child(
                                                    Icon::new(if tc.expanded {
                                                        IconName::ChevronUp
                                                    } else {
                                                        IconName::ChevronDown
                                                    })
                                                    .size(px(10.5)),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("sh-out-{}", tc.call_id)))
                                        .max_h(px(if tc.expanded { 320.0 } else { 180.0 }))
                                        .overflow_y_scrollbar()
                                        .px(px(13.0))
                                        .pb(px(10.0))
                                        .pt(px(4.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.2))
                                        .line_height(px(16.5))
                                        .text_color(tokens.text_muted)
                                        .child(display_out),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_diff_card(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(diff) = tc.diff.as_ref() else {
            return self.render_borderless_tool_row(tc, tokens, window, cx);
        };
        let style = self.effective_diff_style(cx);
        let (added, removed) = diff.line_stats();
        let rel_path = self.relative_display_path(&diff.path);
        let open_path = self.resolve_path(&diff.path);
        let is_dark = tokens.is_dark;
        let card_bg = if is_dark {
            rgb_hex(0x131416).opacity(0.80)
        } else {
            Hsla::black().opacity(0.035)
        };
        let border_c = if is_dark {
            Hsla::white().opacity(0.09)
        } else {
            Hsla::black().opacity(0.10)
        };
        let call_id = tc.call_id.clone();

        div()
            .id(SharedString::from(format!("diff-{}", tc.call_id)))
            .rounded(px(10.0))
            .bg(card_bg)
            .border_1()
            .border_color(border_c)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(11.0))
                    .py(px(6.5))
                    .border_b_1()
                    .border_color(border_c.opacity(0.65))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("diff-open-{}", tc.call_id)))
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(AgentPaneEvent::OpenFile {
                                    path: open_path.clone(),
                                });
                            }))
                            .child(
                                Icon::new(IconName::FileCode)
                                    .size(px(12.0))
                                    .text_color(rgb_hex(0xE8B968)),
                            )
                            .child(
                                div()
                                    .font_family("Menlo")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .truncate()
                                    .child(rel_path),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family("Menlo")
                                    .text_color(rgb_hex(0x5EB878))
                                    .child(format!("+{added}")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family("Menlo")
                                    .text_color(rgb_hex(0xF27983))
                                    .child(format!("−{removed}")),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .children(AgentDiffViewStyle::ALL.iter().copied().map(|st| {
                                let active = st == style;
                                div()
                                    .id(SharedString::from(format!(
                                        "diff-mode-{}-{}",
                                        tc.call_id,
                                        st.label()
                                    )))
                                    .cursor_pointer()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(if active {
                                        Hsla::white().opacity(0.11)
                                    } else {
                                        Hsla::transparent_black()
                                    })
                                    .text_size(px(10.0))
                                    .text_color(if active {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.diff_style_override = Some(st);
                                        cx.notify();
                                    }))
                                    .child(st.label())
                            }))
                            .child(
                                div()
                                    .id(SharedString::from(format!("diff-exp-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .px(px(4.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(sess) = &this.session {
                                            sess.toggle_item_expanded(&call_id);
                                            this.poll_session(cx);
                                        }
                                    }))
                                    .child(
                                        Icon::new(if tc.expanded {
                                            IconName::ChevronUp
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                    ),
                            ),
                    ),
            )
            .when_some(
                smooth_reveal(
                    SharedString::from(format!("diff-reveal-{}", tc.call_id)),
                    style != AgentDiffViewStyle::Compact || tc.expanded,
                    window,
                    cx,
                    |_window, _cx| render_inline_diff_body(diff, style, tc.expanded, tokens),
                ),
                |el, body| el.child(body),
            )
            .into_any_element()
    }

    /// Quiet inline subagent reference row (the live cards live in the dock right above the composer!)
    fn render_subagent_inline_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workers: Vec<&AgentSubagentWorker> = self
            .snapshot
            .subagents
            .iter()
            .filter(|w| w.parent_call_id == tc.call_id)
            .collect();
        let first_wid = workers.first().map(|w| w.id.clone());
        let running = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Running)
            .count();

        div()
            .id(SharedString::from(format!("sub-inline-{}", tc.call_id)))
            .cursor_pointer()
            .py(px(2.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .hover(|s| s.text_color(tokens.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(wid) = &first_wid {
                    this.inspecting_worker_id = Some(wid.clone());
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .children(workers.iter().take(3).map(|w| {
                        let (dot, _) = subagent_role_colors(&w.agent_role, w.status);
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded_full()
                            .bg(dot)
                            .ml(px(-2.0))
                    })),
            )
            .child(if workers.is_empty() {
                tc.title.clone()
            } else if running > 0 {
                format!("{running}/{} Agents", workers.len())
            } else {
                format!("{} Agent(s) completed", workers.len())
            })
            .child(Icon::new(IconName::ChevronRight).size(px(11.0)))
            .into_any_element()
    }

    fn render_mcp_tool_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let server = tc.mcp_server.as_deref().unwrap_or("mcp");
        let tool = tc.mcp_tool.as_deref().unwrap_or(&tc.name);
        let call_id = tc.call_id.clone();
        let detailed_cards =
            cx.global::<AppThemeState>().settings.agent_tool_display == AgentToolDisplay::DetailedCards;
        let is_dark = tokens.is_dark;
        let status_col = tool_status_color(tc.status);
        let status_label = match tc.status {
            AgentToolStatus::Running => "Running",
            AgentToolStatus::Completed => "Done",
            AgentToolStatus::Failed => "Failed",
        };

        div()
            .id(SharedString::from(format!("mcp-tc-{}", tc.call_id)))
            .when(detailed_cards && !tc.expanded, |d| {
                d.px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(9.0))
                    .bg(if is_dark {
                        rgb_hex(0x131416).opacity(0.68)
                    } else {
                        Hsla::black().opacity(0.035)
                    })
                    .border_1()
                    .border_color(if is_dark {
                        Hsla::white().opacity(0.08)
                    } else {
                        Hsla::black().opacity(0.08)
                    })
            })
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .id(SharedString::from(format!("mcp-tc-h-{}", tc.call_id)))
                    .cursor_pointer()
                    .py(px(2.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(tokens.text_muted)
                    .hover(|s| s.text_color(tokens.text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) = &this.session {
                            sess.toggle_item_expanded(&call_id);
                            this.poll_session(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(if tc.status == AgentToolStatus::Running {
                                render_working_ring(self.anim_phase, 12.0)
                            } else {
                                Icon::new(IconName::Blocks)
                                    .size(px(12.5))
                                    .text_color(rgb_hex(0x6BB5AC))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(rgb_hex(0x4C847E).opacity(0.20))
                                    .border_1()
                                    .border_color(rgb_hex(0x8AC5BD).opacity(0.32))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb_hex(0x9AD2CA))
                                    .child(server.to_string()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(tokens.text)
                                    .child(tool.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(tc.duration_ms, |el, d| {
                                el.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(format_duration_ms(d)),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .text_size(px(10.5))
                                    .text_color(status_col)
                                    .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(status_col))
                                    .child(status_label),
                            )
                            .child(
                                Icon::new(if tc.expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(11.0))
                                .text_color(tokens.text_faint),
                            ),
                    ),
            )
            .when_some(
                smooth_reveal(
                    SharedString::from(format!("mcp-io-reveal-{}", tc.call_id)),
                    tc.expanded,
                    window,
                    cx,
                    |_window, cx| self.render_tool_io_drawer(tc, tokens, cx),
                ),
                |el, body| el.child(body),
            )
            .into_any_element()
    }

    fn render_web_tool_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = self.render_borderless_tool_row(tc, tokens, window, cx);
        if tc.sources.is_empty() {
            return base;
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(base)
            .child(
                div()
                    .pl(px(20.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(tc.sources.iter().enumerate().map(|(i, (title, url))| {
                        let short: String = title.chars().take(36).collect();
                        div()
                            .id(SharedString::from(format!("web-src-{}-{i}", tc.call_id)))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(Hsla::white().opacity(0.05))
                            .border_1()
                            .border_color(Hsla::white().opacity(0.09))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.5))
                            .text_color(tokens.text_muted)
                            .child(Icon::new(IconName::ExternalLink).size(px(9.5)))
                            .child(if short.is_empty() { url.clone() } else { short })
                    })),
            )
            .into_any_element()
    }

    /// Crisp borderless single-line (or framed card) tool row matching Screenshot 11.18.57 PM.
    /// Clicking any file or folder read/listed/searched by the agent opens a preview pane right
    /// beside the Agent; the chevron toggle expands the raw tool I/O drawer independently.
    fn render_borderless_tool_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (mut icon, mut accent) = tool_category_visual(tc.category);
        let call_id_row = tc.call_id.clone();
        let call_id_chevron = tc.call_id.clone();
        let detailed_cards =
            cx.global::<AppThemeState>().settings.agent_tool_display == AgentToolDisplay::DetailedCards;
        let is_dark = tokens.is_dark;
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.055)
        } else {
            Hsla::black().opacity(0.045)
        };
        let subtitle = tc
            .intent
            .clone()
            .or_else(|| tc.file_path.as_ref().map(|p| self.relative_display_path(p)))
            .unwrap_or_else(|| tc.title.clone());
        let preview_target = self.tool_preview_target(tc);
        let is_dir_target = preview_target.as_ref().is_some_and(|(_, is_dir)| *is_dir);
        if is_dir_target {
            icon = IconName::Folder;
            accent = rgb_hex(0xE8B968);
        }
        let row_open_path = preview_target.as_ref().map(|(p, _)| p.clone());
        let badge_open_path = row_open_path.clone();

        div()
            .id(SharedString::from(format!("tool-row-{}", tc.call_id)))
            .when(detailed_cards && !tc.expanded, |d| {
                d.px(px(10.0))
                    .py(px(5.5))
                    .rounded(px(9.0))
                    .bg(if is_dark {
                        rgb_hex(0x131416).opacity(0.68)
                    } else {
                        Hsla::black().opacity(0.035)
                    })
                    .border_1()
                    .border_color(if is_dark {
                        Hsla::white().opacity(0.08)
                    } else {
                        Hsla::black().opacity(0.08)
                    })
            })
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{}", tc.call_id)))
                    .cursor_pointer()
                    .px(px(4.0))
                    .mx(px(-4.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.2))
                    .text_color(tokens.text_muted)
                    .hover(move |s| s.bg(hover_bg).text_color(tokens.text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = &row_open_path {
                            cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                            cx.stop_propagation();
                        } else if let Some(sess) = &this.session {
                            sess.toggle_item_expanded(&call_id_row);
                            this.poll_session(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(if tc.status == AgentToolStatus::Running {
                                render_working_ring(self.anim_phase, 12.0)
                            } else {
                                Icon::new(icon)
                                    .size(px(12.5))
                                    .text_color(if tc.status == AgentToolStatus::Failed {
                                        rgb_hex(0xF27983)
                                    } else {
                                        accent.opacity(0.88)
                                    })
                                    .into_any_element()
                            })
                            .child(div().min_w_0().truncate().child(subtitle)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(tc.duration_ms, |el, d| {
                                el.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(format_duration_ms(d)),
                                )
                            })
                            .when_some(badge_open_path, |el, p| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("tool-open-{}", tc.call_id)))
                                        .cursor_pointer()
                                        .text_size(px(10.5))
                                        .text_color(rgb_hex(0x8AC5BD))
                                        .hover(|s| s.underline())
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                                            cx.stop_propagation();
                                        }))
                                        .child(if is_dir_target { "Browse" } else { "Preview" }),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-exp-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.5))
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(sess) = &this.session {
                                            sess.toggle_item_expanded(&call_id_chevron);
                                            this.poll_session(cx);
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        Icon::new(if tc.expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .size(px(10.5))
                                        .text_color(tokens.text_faint),
                                    ),
                            ),
                    ),
            )
            .when_some(
                smooth_reveal(
                    SharedString::from(format!("tool-io-reveal-{}", tc.call_id)),
                    tc.expanded,
                    window,
                    cx,
                    |_window, cx| self.render_tool_io_drawer(tc, tokens, cx),
                ),
                |el, body| el.child(body),
            )
            .into_any_element()
    }

    fn render_tool_io_drawer(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pretty_input = pretty_json_clip(&tc.input_json, 2200);
        let output_clip: String = strip_ansi_basic(&tc.output_text)
            .chars()
            .take(3600)
            .collect();
        let copy_key = format!("io-{}", tc.call_id);
        let copied = self.is_copied(&copy_key);
        let copy_text = format!(
            "Tool: {}\n\nArguments:\n{}\n\nResult:\n{}",
            tc.title,
            pretty_input,
            output_clip
        );
        let status_col = tool_status_color(tc.status);
        let status_label = match tc.status {
            AgentToolStatus::Running => "Running",
            AgentToolStatus::Completed => "Completed",
            AgentToolStatus::Failed => "Failed",
        };
        let border_c = if is_dark {
            Hsla::white().opacity(0.09)
        } else {
            Hsla::black().opacity(0.09)
        };

        div()
            .ml(px(18.0))
            .rounded(px(9.0))
            .bg(if is_dark {
                rgb_hex(0x121417).opacity(0.88)
            } else {
                Hsla::black().opacity(0.04)
            })
            .border_1()
            .border_color(border_c)
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Structured Inspector Header
            .child(
                div()
                    .px(px(10.0))
                    .py(px(5.5))
                    .border_b_1()
                    .border_color(border_c.opacity(0.75))
                    .bg(if is_dark {
                        Hsla::white().opacity(0.025)
                    } else {
                        Hsla::black().opacity(0.025)
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(status_col)
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(status_col))
                                    .child(status_label),
                            )
                            .when_some(tc.duration_ms, |el, d| {
                                el.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(format_duration_ms(d)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("io-copy-{}", tc.call_id)))
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|s| {
                                s.bg(if is_dark {
                                    Hsla::white().opacity(0.08)
                                } else {
                                    Hsla::black().opacity(0.06)
                                })
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.0))
                            .text_color(if copied {
                                rgb_hex(0x5EB878)
                            } else {
                                tokens.text_muted
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback(
                                    copy_key.clone(),
                                    copy_text.clone(),
                                    cx,
                                );
                            }))
                            .child(
                                Icon::new(if copied {
                                    IconName::Check
                                } else {
                                    IconName::Copy
                                })
                                .size(px(10.0)),
                            )
                            .child(if copied { "Copied" } else { "Copy" }),
                    ),
            )
            // Arguments & Result with independent bounded scrolling
            .child(
                div()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.8))
                    .line_height(px(15.8))
                    .when(!pretty_input.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text_faint)
                                        .child("ARGUMENTS"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("io-in-{}", tc.call_id)))
                                        .max_h(px(150.0))
                                        .overflow_y_scrollbar()
                                        .text_color(tokens.text_muted)
                                        .child(pretty_input),
                                ),
                        )
                    })
                    .when(!output_clip.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text_faint)
                                        .child("RESULT"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("io-out-{}", tc.call_id)))
                                        .max_h(px(220.0))
                                        .overflow_y_scrollbar()
                                        .text_color(tokens.text)
                                        .child(output_clip),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    // ── Sailry Warm-Amber Inline Approval & Question Callouts ────────────────

    fn render_permission_callout(
        &self,
        p: &AgentPermissionPrompt,
        _tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt_id = p.id.clone();
        let amber = rgb_hex(0xEAB308);
        div()
            .id(SharedString::from(format!("perm-{}", p.id)))
            .py(px(5.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .text_color(amber)
                    .child(Icon::new(IconName::ShieldAlert).size(px(13.5)).text_color(amber))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(p.tool_name.clone()),
                    )
                    .child(
                        div()
                            .font_family("Menlo")
                            .text_size(px(12.0))
                            .truncate()
                            .child(p.summary.clone()),
                    )
                    .when_some(p.resolved.clone(), |el, res| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb_hex(0x5EB878))
                                .child(format!("· {res}")),
                        )
                    }),
            )
            .when(p.resolved.is_none(), |el| {
                el.child(
                    div()
                        .pl(px(21.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(p.options.iter().map(|opt| {
                            let pid = prompt_id.clone();
                            let oid = opt.option_id.clone();
                            let lbl = opt.name.clone();
                            let is_allow = opt.kind.contains("allow")
                                || opt.name.to_ascii_lowercase().contains("allow");
                            let btn = Button::new(SharedString::from(format!(
                                "perm-opt-{}-{}",
                                p.id, opt.option_id
                            )))
                            .label(opt.name.clone())
                            .xsmall();
                            let btn = if is_allow { btn.primary() } else { btn.outline() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(sess) = &this.session {
                                    sess.respond_permission(&pid, Some(&oid), &lbl);
                                    this.poll_session(cx);
                                }
                            }))
                        }))
                        .child(
                            Button::new(SharedString::from(format!("perm-cancel-{}", p.id)))
                                .label("Decline")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(sess) = &this.session {
                                        sess.respond_permission(&prompt_id, None, "Declined");
                                        this.poll_session(cx);
                                    }
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_elicitation_callout(
        &self,
        e: &AgentElicitationPrompt,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt_id = e.id.clone();
        let selections = self.elicitation_answers.get(&e.id);
        let amber = rgb_hex(0xEAB308);

        div()
            .id(SharedString::from(format!("elicit-{}", e.id)))
            .py(px(5.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .text_color(amber)
                    .child(Icon::new(IconName::Sparkles).size(px(13.0)).text_color(amber))
                    .child(div().font_weight(FontWeight::MEDIUM).child(e.message.clone()))
                    .when_some(e.resolved.clone(), |el, r| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb_hex(0x5EB878))
                                .child(format!("· {r}")),
                        )
                    }),
            )
            .when(e.resolved.is_none(), |el| {
                let mut container = el;
                for field in &e.fields {
                    let current = selections
                        .and_then(|m| m.get(&field.key))
                        .cloned()
                        .or_else(|| field.default_value.clone())
                        .or_else(|| field.options.first().cloned())
                        .unwrap_or_default();
                    let choices: Vec<String> = if !field.options.is_empty() {
                        field.options.clone()
                    } else if field.is_bool {
                        vec!["true".to_string(), "false".to_string()]
                    } else {
                        Vec::new()
                    };
                    if !choices.is_empty() {
                        container = container.child(
                            div()
                                .pl(px(21.0))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(choices.into_iter().map(|opt| {
                                    let selected = opt == current;
                                    let pid = e.id.clone();
                                    let fkey = field.key.clone();
                                    let opt_val = opt.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "elicit-opt-{}-{}-{}",
                                            e.id, field.key, opt
                                        )))
                                        .cursor_pointer()
                                        .px(px(10.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(if selected {
                                            rgb_hex(0x4C847E).opacity(0.32)
                                        } else {
                                            Hsla::white().opacity(0.06)
                                        })
                                        .border_1()
                                        .border_color(if selected {
                                            rgb_hex(0x8AC5BD).opacity(0.65)
                                        } else {
                                            Hsla::white().opacity(0.12)
                                        })
                                        .text_size(px(11.5))
                                        .text_color(tokens.text)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.elicitation_answers
                                                .entry(pid.clone())
                                                .or_default()
                                                .insert(fkey.clone(), opt_val.clone());
                                            cx.notify();
                                        }))
                                        .child(opt)
                                })),
                        );
                    }
                }
                let pid_accept = prompt_id.clone();
                let fields_clone = e.fields.clone();
                let pid_decline = prompt_id.clone();
                container.child(
                    div()
                        .pl(px(21.0))
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            Button::new(SharedString::from(format!("elicit-ok-{}", e.id)))
                                .label("Continue")
                                .xsmall()
                                .primary()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut obj = Map::new();
                                    let chosen = this.elicitation_answers.get(&pid_accept);
                                    let mut summary = Vec::new();
                                    for f in &fields_clone {
                                        let val = chosen
                                            .and_then(|m| m.get(&f.key))
                                            .cloned()
                                            .or_else(|| f.default_value.clone())
                                            .or_else(|| f.options.first().cloned())
                                            .unwrap_or_default();
                                        if f.is_bool {
                                            obj.insert(f.key.clone(), json!(val == "true"));
                                        } else {
                                            obj.insert(f.key.clone(), json!(val));
                                        }
                                        summary.push(val);
                                    }
                                    let lbl = if summary.is_empty() {
                                        "Accepted".to_string()
                                    } else {
                                        summary.join(", ")
                                    };
                                    if let Some(sess) = &this.session {
                                        sess.respond_elicitation(
                                            &pid_accept,
                                            "accept",
                                            Some(Value::Object(obj)),
                                            &lbl,
                                        );
                                        this.poll_session(cx);
                                    }
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("elicit-no-{}", e.id)))
                                .label("Decline")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(sess) = &this.session {
                                        sess.respond_elicitation(
                                            &pid_decline,
                                            "decline",
                                            None,
                                            "Declined",
                                        );
                                        this.poll_session(cx);
                                    }
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_notice_pill(
        &self,
        id: &str,
        text: &str,
        is_error: bool,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("notice-{id}")))
            .px(px(11.0))
            .py(px(6.5))
            .rounded(px(8.0))
            .bg(if is_error {
                rgb_hex(0xEF4444).opacity(0.14)
            } else {
                Hsla::white().opacity(0.05)
            })
            .border_1()
            .border_color(if is_error {
                rgb_hex(0xEF4444).opacity(0.35)
            } else {
                Hsla::white().opacity(0.09)
            })
            .text_size(px(11.5))
            .text_color(if is_error {
                rgb_hex(0xFCA5A5)
            } else {
                tokens.text_muted
            })
            .child(text.to_string())
            .into_any_element()
    }

    // ── Click-In Subagent Worker Inspector ───────────────────────────────────

    fn render_worker_inspector(
        &self,
        worker: &AgentSubagentWorker,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (dot_color, role_bg) = subagent_role_colors(&worker.agent_role, worker.status);
        let pct = worker.completion_percent.unwrap_or(0) as f32 / 100.0;
        let is_dark = tokens.is_dark;
        let card_bg = if is_dark {
            rgb_hex(0x131416).opacity(0.84)
        } else {
            Hsla::black().opacity(0.04)
        };
        let border_c = if is_dark {
            Hsla::white().opacity(0.09)
        } else {
            Hsla::black().opacity(0.10)
        };

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("agent-worker-inspector")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.worker_scroll)
                    .px(px(24.0))
                    .py(px(14.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(780.0))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .p(px(14.0))
                                    .rounded(px(11.0))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(rgb_hex(0xC99E57).opacity(0.42))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(
                                                        Icon::new(subagent_role_icon(&worker.agent_role))
                                                            .size(px(14.0))
                                                            .text_color(dot_color),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(7.0))
                                                            .py(px(1.5))
                                                            .rounded(px(5.0))
                                                            .bg(role_bg)
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .child(worker.agent_role.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(13.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .child(worker.description.clone()),
                                                    ),
                                            )
                                            .child(
                                                Button::new("worker-insp-back")
                                                    .icon(IconName::ArrowLeft)
                                                    .label("Back to Main (Esc)")
                                                    .xsmall()
                                                    .ghost()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.inspecting_worker_id = None;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(12.0))
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_muted)
                                            .when_some(worker.resolved_model.clone(), |el, m| {
                                                el.child(format!("Model: {m}"))
                                            })
                                            .when_some(worker.resolved_thinking.clone(), |el, t| {
                                                el.child(format!("Effort: {t}"))
                                            })
                                            .child(format!("Tools: {}", worker.tool_count))
                                            .child(format!("Tokens: {}", format_tokens(worker.tokens)))
                                            .when(worker.cost_usd > 0.0, |el| {
                                                el.child(format!("${:.4}", worker.cost_usd))
                                            })
                                            .when(worker.duration_ms > 0, |el| {
                                                el.child(format_duration_ms(worker.duration_ms))
                                            }),
                                    )
                                    .when(worker.completion_percent.is_some(), |el| {
                                        el.child(render_mini_telemetry_bar(pct, is_dark))
                                    }),
                            )
                            .when(
                                worker.current_tool.is_some() || !worker.recent_tools.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .p(px(12.0))
                                            .rounded(px(10.0))
                                            .bg(card_bg)
                                            .border_1()
                                            .border_color(border_c)
                                            .flex()
                                            .flex_col()
                                            .gap(px(5.0))
                                            .when_some(worker.current_tool.clone(), |el2, ct| {
                                                let args =
                                                    worker.current_tool_args.clone().unwrap_or_default();
                                                el2.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(11.5))
                                                        .text_color(rgb_hex(0xE8B968))
                                                        .child(
                                                            Icon::new(IconName::Play)
                                                                .size(px(10.5))
                                                                .text_color(rgb_hex(0xE8B968)),
                                                        )
                                                        .child(ct)
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_color(tokens.text_muted)
                                                                .child(args),
                                                        ),
                                                )
                                            })
                                            .children(worker.recent_tools.iter().rev().take(16).map(
                                                |rt| {
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(11.0))
                                                        .text_color(tokens.text_muted)
                                                        .child(
                                                            Icon::new(IconName::Check)
                                                                .size(px(10.5))
                                                                .text_color(rgb_hex(0x5EB878)),
                                                        )
                                                        .child(rt.tool.clone())
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_color(tokens.text_faint)
                                                                .child(rt.args.clone()),
                                                        )
                                                },
                                            )),
                                    )
                                },
                            )
                            .when_some(
                                worker.final_output.clone().or_else(|| {
                                    (!worker.recent_output.is_empty())
                                        .then(|| worker.recent_output.join("\n"))
                                }),
                                |el, out| {
                                    el.child(
                                        div()
                                            .p(px(14.0))
                                            .rounded(px(10.0))
                                            .bg(card_bg)
                                            .border_1()
                                            .border_color(border_c)
                                            .text_size(px(13.0))
                                            .line_height(px(20.0))
                                            .text_color(tokens.text)
                                            .child(
                                                TextView::markdown(
                                                    SharedString::from(format!("worker-md-{}", worker.id)),
                                                    out,
                                                )
                                                .selectable(true),
                                            ),
                                    )
                                },
                            )
                            .when_some(worker.error.clone(), |el, err| {
                                el.child(self.render_notice_pill("worker-err", &err, true, tokens))
                            }),
                    ),
            )
            .vertical_scrollbar(&self.worker_scroll)
            .into_any_element()
    }

    // ── Unified Composer Dock (Subagent/Job Tray + Context Bar + Composer) ──
    // Faithfully matches Reference Screenshot 11.19.21 PM + Sailry frame_02/03/04!

    fn render_composer_dock(
        &self,
        tokens: &ThemeTokens,
        hero_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let settings = cx.global::<AppThemeState>().settings.clone();
        let show_workers = settings.agent_show_live_workers;
        let show_ctx_line = settings.agent_show_context_line;
        let show_provider_icon = settings.agent_show_provider_icon;
        let docked_flat = settings.agent_composer_shape == AgentComposerShape::DockedFlat;
        let composer_bg = if is_dark {
            rgb_hex(0x161719).opacity(0.90)
        } else {
            Hsla::white().opacity(0.92)
        };
        let border_c = if self.snapshot.status == AgentRunStatus::Streaming {
            rgb_hex(0x8AC5BD).opacity(0.38)
        } else if is_dark {
            Hsla::white().opacity(0.11)
        } else {
            Hsla::black().opacity(0.12)
        };
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.06)
        };

        let model_opt = self.snapshot.config_option("model");
        let thinking_opt = self
            .snapshot
            .config_option("thought_level")
            .or_else(|| self.snapshot.config_option("thinking"));
        let mode_opt = self.snapshot.config_option("mode");

        let model_raw_id = model_opt
            .map(|o| o.current_value.clone())
            .unwrap_or_else(|| "google-ai-ultra/gemini-4-neon".to_string());
        let model_label = model_opt
            .map(|o| shorten_model_label(o.current_label()))
            .unwrap_or_else(|| "Gemini 4 Neon".to_string());
        let (_, _, _, prov_col) = infer_provider_meta(&model_raw_id);
        let thinking_val = self
            .local_thinking_override
            .clone()
            .or_else(|| thinking_opt.map(|o| o.current_value.clone()))
            .unwrap_or_else(|| "high".to_string());
        let mode_label = mode_opt
            .map(|o| o.current_label().to_string())
            .unwrap_or_else(|| "Default".to_string());

        let is_streaming = self.snapshot.status == AgentRunStatus::Streaming;
        let current_input = self.composer.read(cx).value().to_string();
        let slash_matches = matching_slash_commands(&current_input, &self.snapshot.slash_commands);

        // Compact single-row composer folding when `keep_composer_open == false` & unfocused
        if !hero_mode
            && !settings.agent_keep_composer_open
            && !self.composer_focused
            && current_input.trim().is_empty()
            && self.overlay == ActiveOverlay::None
            && !is_streaming
        {
            let title = self
                .snapshot
                .session_title
                .clone()
                .unwrap_or_else(|| "Continue conversation…".to_string());
            let pct = self.snapshot.usage.context_percent();
            return div()
                .id("composer-collapsed-bar")
                .cursor_pointer()
                .w_full()
                .h(px(38.0))
                .px(px(14.0))
                .rounded(px(if docked_flat { 9.0 } else { 13.0 }))
                .bg(composer_bg)
                .border_1()
                .border_color(border_c)
                .hover(move |s| s.border_color(rgb_hex(0x8AC5BD).opacity(0.42)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.composer_focused = true;
                    this.composer.read(cx).focus_handle(cx).focus(window, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::MessageCircle)
                                .size(px(13.0))
                                .text_color(tokens.text_muted),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(tokens.text_muted)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint)
                        .child(model_label)
                        .when(self.snapshot.usage.context_window > 0, |el| {
                            el.child(format!("{pct}%"))
                        }),
                )
                .into_any_element();
        }

        let repo_name = self
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        let ratio = self.snapshot.usage.context_ratio();
        let pane_key = self.pane_id.0.as_u128() as u64;
        let smooth_ctx_ratio = spring_f32(
            ("agent-ctx-ratio", pane_key),
            ratio,
            progress_spring(),
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let slash_pres = sample_presence(
            ("agent-slash-pres", pane_key),
            !slash_matches.is_empty(),
            popover_transition(),
            window,
            cx,
        );
        let slash_t = slash_pres.progress.clamp(0.0, 1.0);
        let ctx_window_label = if self.snapshot.usage.context_window > 0 {
            format_tokens(self.snapshot.usage.context_window)
        } else {
            "200k".to_string()
        };
        let (diff_add, diff_del) = self.session_diff_totals();
        let (pending_perms, pending_asks) = self.pending_approval_counts();
        let turn_elapsed = self.snapshot.usage.turn_started_ms.and_then(|start| {
            let ms = now_unix_ms().saturating_sub(start);
            (ms >= 400).then(|| format_duration_ms(ms))
        });

        let has_workers = show_workers && !self.snapshot.subagents.is_empty();
        let workers_done = self
            .snapshot
            .subagents
            .iter()
            .filter(|w| w.status == AgentToolStatus::Completed)
            .count();
        let workers_total = self.snapshot.subagents.len();
        let total_pending_approvals = pending_perms + pending_asks;
        let oldest_pending_approval = self.snapshot.items.iter().find(|it| match it {
            AgentTranscriptItem::Permission(p) => p.resolved.is_none(),
            AgentTranscriptItem::Elicitation(e) => e.resolved.is_none(),
            _ => false,
        });

        let workers_dock_reveal = if has_workers {
            smooth_reveal(
                ("agent-workers-dock-reveal", pane_key),
                self.workers_dock_expanded,
                window,
                cx,
                |window, cx| self.render_subagent_dock_above_composer(tokens, window, cx),
            )
        } else {
            None
        };
        let queue_reveal = if !self.snapshot.queued_messages.is_empty() {
            smooth_reveal(
                ("agent-queue-reveal", pane_key),
                self.queue_expanded,
                window,
                cx,
                |_window, _cx| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(self.snapshot.queued_messages.iter().map(|q| {
                            div()
                                .pl(px(17.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(if q.is_steering {
                                            rgb_hex(0xE8B968)
                                        } else {
                                            rgb_hex(0x8AC5BD)
                                        })
                                        .child(if q.is_steering { "Steer" } else { "Next" }),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(tokens.text_muted)
                                        .child(q.text.clone()),
                                )
                        }))
                        .into_any_element()
                },
            )
        } else {
            None
        };
        let todo_trigger_el = (!hero_mode && !self.snapshot.plan.is_empty())
            .then(|| self.render_composer_todo_button(tokens, window, cx));

        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.0))
            // Anchored `/` Slash Command Completion Popover
            .when(!slash_matches.is_empty(), |el| {
                el.child(self.render_slash_popover(&slash_matches, tokens, slash_t, cx))
            })
            // 1. Live Status Line + Sailry Activity Capsules (active conversation only)
            .when(!hero_mode, |el| {
                el.child(
                    div()
                        .px(px(4.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            // Left: Working timer + Sailry telemetry capsules (diff, tasks, compaction, retry)
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(7.0))
                                .when(is_streaming, |r| {
                                    r.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_size(px(11.5))
                                            .text_color(tokens.text_muted)
                                            .child(render_working_ring(self.anim_phase, 13.0))
                                            .when_some(turn_elapsed.clone(), |t, dur| t.child(dur))
                                            .child("Working"),
                                    )
                                })
                                .when(diff_add > 0 || diff_del > 0, |r| {
                                    r.child(
                                        div()
                                            .h(px(22.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .bg(Hsla::white().opacity(0.05))
                                            .border_1()
                                            .border_color(Hsla::white().opacity(0.09))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .font_family("Menlo")
                                            .text_size(px(10.5))
                                            .child(
                                                div()
                                                    .text_color(rgb_hex(0x5EB878))
                                                    .child(format!("+{diff_add}")),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb_hex(0xF27983))
                                                    .child(format!("−{diff_del}")),
                                            ),
                                    )
                                })
                                .when(pending_perms > 0, |r| {
                                    r.child(
                                        div()
                                            .id("capsule-approvals")
                                            .cursor_pointer()
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0xEAB308).opacity(0.14))
                                            .border_1()
                                            .border_color(rgb_hex(0xEAB308).opacity(0.45))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb_hex(0xFACC15))
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.transcript_scroll.scroll_to_bottom();
                                            }))
                                            .child(Icon::new(IconName::ShieldAlert).size(px(11.0)))
                                            .child(format!("{pending_perms} awaiting approval")),
                                    )
                                })
                                .when(pending_asks > 0, |r| {
                                    r.child(
                                        div()
                                            .id("capsule-asks")
                                            .cursor_pointer()
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0x60A5FA).opacity(0.14))
                                            .border_1()
                                            .border_color(rgb_hex(0x60A5FA).opacity(0.45))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb_hex(0x93C5FD))
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.transcript_scroll.scroll_to_bottom();
                                            }))
                                            .child("Waiting for answer"),
                                    )
                                })
                                .when_some(self.snapshot.compaction.as_ref(), |r, c| {
                                    r.child(
                                        div()
                                            .h(px(22.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0x4C847E).opacity(0.20))
                                            .border_1()
                                            .border_color(rgb_hex(0x8AC5BD).opacity(0.36))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(10.5))
                                            .text_color(rgb_hex(0xA6DDD5))
                                            .child(if c.active {
                                                "Compacting…"
                                            } else {
                                                "Compacted"
                                            }),
                                    )
                                })
                                .when_some(self.snapshot.retry.as_ref(), |r, rt| {
                                    r.child(
                                        div()
                                            .h(px(22.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0xF59E0B).opacity(0.16))
                                            .border_1()
                                            .border_color(rgb_hex(0xF59E0B).opacity(0.38))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.5))
                                            .text_color(rgb_hex(0xFCD34D))
                                            .child(format!(
                                                "Retry {}/{}",
                                                rt.attempt, rt.max_attempts
                                            )),
                                    )
                                }),
                        )
                        // Right: OG TermEmu inline Todo trigger (`[ring] active task  done/total ^`)
                        // + collapsed worker count toggle (`✓ 2`) when dock is collapsed
                        .child(
                            div()
                                .ml_auto()
                                .min_w_0()
                                .max_w(relative(0.55))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(6.0))
                                .when_some(todo_trigger_el, |r, el| r.child(el))
                                .when(has_workers && !self.workers_dock_expanded, |r| {
                                    r.child(
                                        div()
                                            .id("workers-expand-pill")
                                            .cursor_pointer()
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .text_size(px(11.0))
                                            .text_color(rgb_hex(0x5EB878))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workers_dock_expanded = true;
                                                cx.notify();
                                            }))
                                            .child(format!("✓ {workers_done}/{workers_total}")),
                                    )
                                }),
                        ),
                )
            })
            // 2. Clickable thin Context Line (`30% ────── 1M`) directly above subagents/composer
            //    (matching Reference Screenshots 11.18.57, 11.19.21 & 11.33.18 PM!)
            .when(show_ctx_line && !hero_mode && self.snapshot.usage.context_window > 0, |el| {
                let pct_f = smooth_ctx_ratio.clamp(0.02, 1.0);
                el.child(
                    div()
                        .id("composer-context-line")
                        .cursor_pointer()
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .hover(move |s| s.bg(hover_bg.opacity(0.6)))
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlay = if this.overlay == ActiveOverlay::ContextBreakdown {
                                ActiveOverlay::None
                            } else {
                                ActiveOverlay::ContextBreakdown
                            };
                            cx.notify();
                        }))
                        .child({
                            let pct_str = format_context_percent(&self.snapshot.usage);
                            let used_str = format_tokens(self.snapshot.usage.context_tokens);
                            let cost_part = if self.snapshot.usage.cost_usd > 0.0005 {
                                format!(" · ${:.3}", self.snapshot.usage.cost_usd)
                            } else {
                                String::new()
                            };
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(format!("{pct_str} · {used_str}{cost_part}"))
                                .child(ctx_window_label)
                        })
                        .child(
                            div()
                                .w_full()
                                .h(px(2.5))
                                .rounded_full()
                                .bg(Hsla::white().opacity(0.08))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(pct_f))
                                        .rounded_full()
                                        .bg(context_ring_color(ratio).opacity(0.82)),
                                ),
                        ),
                )
            })
            // 3. SUBAGENTS & BACKGROUND JOBS DOCK RIGHT ABOVE THE COMPOSER
            //    (EXACT layout from Reference Screenshot 11.19.21 PM — click any card to inspect!)
            .when_some(workers_dock_reveal, |el, dock| el.child(dock))
            // 3b. OLDEST-FIRST PENDING APPROVAL / QUESTION QUEUE (`docs/emu-acp-audit.md`)
            //     Shows exactly ONE request at a time with `1 of N pending` badge so approvals
            //     never flood or hide the conversation!
            .when_some(oldest_pending_approval, |el, item| {
                let body = match item {
                    AgentTranscriptItem::Permission(p) => {
                        self.render_permission_callout(p, tokens, cx)
                    }
                    AgentTranscriptItem::Elicitation(e) => {
                        self.render_elicitation_callout(e, tokens, cx)
                    }
                    _ => div().into_any_element(),
                };
                el.child(
                    div()
                        .rounded(px(11.0))
                        .bg(if is_dark {
                            rgb_hex(0x1C1810).opacity(0.92)
                        } else {
                            rgb_hex(0xFFFBEB)
                        })
                        .border_1()
                        .border_color(rgb_hex(0xEAB308).opacity(0.45))
                        .px(px(12.0))
                        .py(px(8.0))
                        .max_h(px(210.0))
                        .overflow_y_scrollbar()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .when(total_pending_approvals > 1, |c| {
                            c.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .px(px(6.5))
                                            .py(px(1.5))
                                            .rounded_full()
                                            .bg(rgb_hex(0xEAB308).opacity(0.20))
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb_hex(0xFACC15))
                                            .child(format!(
                                                "1 of {total_pending_approvals} pending"
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint)
                                            .child("Each choice resolves only this request"),
                                    ),
                            )
                        })
                        .child(body),
                )
            })
            // 4. Collapsible Queued Steering / Follow-up Messages Tray fused to top of composer
            .when(!self.snapshot.queued_messages.is_empty(), |el| {
                let q_count = self.snapshot.queued_messages.len();
                el.child(
                    div()
                        .rounded(px(10.0))
                        .bg(if is_dark {
                            rgb_hex(0x131416).opacity(0.84)
                        } else {
                            Hsla::black().opacity(0.04)
                        })
                        .border_1()
                        .border_color(Hsla::white().opacity(0.08))
                        .px(px(11.0))
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("queue-tray-toggle")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.queue_expanded = !this.queue_expanded;
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(if self.queue_expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(px(11.0)),
                                )
                                .child(format!("{q_count} queued message(s)")),
                        )
                        .when_some(queue_reveal, |qel, body| qel.child(body)),
                )
            })
            // 5. MAIN ELEVATED COMPOSER BOX (honors FloatingCard vs DockedFlat + Provider Badge!)
            .child(
                div()
                    .w_full()
                    .rounded(px(if docked_flat { 8.0 } else { 15.0 }))
                    .bg(composer_bg)
                    .border_1()
                    .border_color(border_c)
                    .when(!docked_flat, |d| d.shadow(floating_shadows()))
                    .px(px(13.0))
                    .pt(px(10.0))
                    .pb(px(9.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(Textarea::new(&self.composer).appearance(false))
                    .child(
                        // Single sleek bottom bar inside the composer
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                // Left: Model + Provider pill + Effort/Mode + Repo folder + Branch
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(9.0))
                                    // Model & Provider + Sailry Effort Slider trigger pill
                                    .child(
                                        div()
                                            .id("composer-model-pill")
                                            .cursor_pointer()
                                            .h(px(27.0))
                                            .pl(px(if show_provider_icon { 5.0 } else { 9.0 }))
                                            .pr(px(9.0))
                                            .rounded_full()
                                            .bg(if self.overlay == ActiveOverlay::ModelAndProvider {
                                                Hsla::white().opacity(0.14)
                                            } else if is_dark {
                                                Hsla::white().opacity(0.07)
                                            } else {
                                                Hsla::black().opacity(0.06)
                                            })
                                            .border_1()
                                            .border_color(if self.overlay == ActiveOverlay::ModelAndProvider {
                                                prov_col.opacity(0.55)
                                            } else {
                                                Hsla::white().opacity(0.10)
                                            })
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.overlay = if this.overlay
                                                    == ActiveOverlay::ModelAndProvider
                                                {
                                                    ActiveOverlay::None
                                                } else {
                                                    ActiveOverlay::ModelAndProvider
                                                };
                                                cx.notify();
                                            }))
                                            .when(show_provider_icon, |el| {
                                                el.child(if is_streaming {
                                                    render_working_ring(self.anim_phase, 15.0)
                                                } else {
                                                    div()
                                                        .w(px(19.0))
                                                        .h(px(19.0))
                                                        .rounded_full()
                                                        .bg(prov_col.opacity(0.18))
                                                        .border_1()
                                                        .border_color(prov_col.opacity(0.44))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(render_provider_svg(
                                                            &model_raw_id,
                                                            11.5,
                                                            prov_col,
                                                        ))
                                                        .into_any_element()
                                                })
                                            })
                                            .when(!show_provider_icon, |el| {
                                                el.child(if is_streaming {
                                                    render_working_ring(self.anim_phase, 11.0)
                                                } else {
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(thinking_effort_colors(&thinking_val).0)
                                                        .into_any_element()
                                                })
                                            })
                                            .child(
                                                div()
                                                    .max_w(px(150.0))
                                                    .truncate()
                                                    .child(model_label),
                                            )
                                            .child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.5))
                                                    .bg(thinking_effort_colors(&thinking_val).1)
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(3.0))
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(
                                                        thinking_effort_colors(&thinking_val).0,
                                                    )
                                                    .child(
                                                        Icon::new(
                                                            if thinking_val.eq_ignore_ascii_case("xhigh")
                                                                || thinking_val.eq_ignore_ascii_case("max")
                                                            {
                                                                IconName::Flame
                                                            } else {
                                                                IconName::Zap
                                                            },
                                                        )
                                                        .size(px(9.5))
                                                        .text_color(
                                                            thinking_effort_colors(&thinking_val).0,
                                                        ),
                                                    )
                                                    .child(thinking_val),
                                            )
                                            .child(
                                                Icon::new(IconName::ChevronDown)
                                                    .size(px(10.5))
                                                    .text_color(tokens.text_muted),
                                            ),
                                    )
                                    // Mode label (Default / Plan — click to cycle!)
                                    .child(
                                        div()
                                            .id("composer-mode-label")
                                            .cursor_pointer()
                                            .px(px(6.0))
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .text_size(px(11.5))
                                            .text_color(tokens.text_muted)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(mo) =
                                                    this.snapshot.config_option("mode")
                                                    && let Some(next) = mo
                                                        .options
                                                        .iter()
                                                        .find(|o| o.value != mo.current_value)
                                                        .map(|o| o.value.clone())
                                                {
                                                    let id = mo.id.clone();
                                                    if let Some(sess) = &this.session {
                                                        sess.set_config_option(&id, &next);
                                                        this.poll_session(cx);
                                                    }
                                                }
                                            }))
                                            .child(mode_label),
                                    )
                                    // Inline repo + LayerFS / git branch metadata
                                    .child(
                                        div()
                                            .id("composer-checkout-inline")
                                            .cursor_pointer()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .text_size(px(11.5))
                                            .text_color(tokens.text_muted)
                                            .hover(|s| s.text_color(tokens.text))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.overlay = if this.overlay
                                                    == ActiveOverlay::WorkspacePopover
                                                {
                                                    ActiveOverlay::None
                                                } else {
                                                    this.isolation_infra = detect_isolation_infra();
                                                    ActiveOverlay::WorkspacePopover
                                                };
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        Icon::new(if self.layerfs_workspace.is_some()
                                                        {
                                                            IconName::Layers
                                                        } else {
                                                            IconName::Folder
                                                        })
                                                        .size(px(11.5))
                                                        .text_color(
                                                            if self.layerfs_workspace.is_some() {
                                                                rgb_hex(0x8AC5BD)
                                                            } else {
                                                                tokens.text_muted
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        div().truncate().max_w(px(110.0)).child(
                                                            if let Some(ws) =
                                                                &self.layerfs_workspace
                                                            {
                                                                ws.branch.clone()
                                                            } else {
                                                                repo_name
                                                            },
                                                        ),
                                                    ),
                                            )
                                            .when_some(self.git_branch.clone(), |el, branch| {
                                                el.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .child(
                                                            Icon::new(IconName::GitBranch)
                                                                .size(px(11.0))
                                                                .text_color(tokens.text_faint),
                                                        )
                                                        .child(branch)
                                                        .when(self.git_dirty_count > 0, |d| {
                                                            d.child(
                                                                div()
                                                                    .w(px(5.5))
                                                                    .h(px(5.5))
                                                                    .rounded_full()
                                                                    .bg(rgb_hex(0xEAB308)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_color(rgb_hex(0xEAB308))
                                                                    .child(format!(
                                                                        "{}",
                                                                        self.git_dirty_count
                                                                    )),
                                                            )
                                                        }),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                // Right: 16×16 Context Ring + circular white Send / Stop button
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(
                                        cx.global::<AppThemeState>().settings.agent_show_context_ring,
                                        |el| {
                                            el.child(
                                                div()
                                                    .id("composer-context-ring-btn")
                                                    .cursor_pointer()
                                                    .p(px(3.0))
                                                    .rounded_full()
                                                    .hover(move |s| s.bg(hover_bg))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.overlay = if this.overlay
                                                            == ActiveOverlay::ContextBreakdown
                                                        {
                                                            ActiveOverlay::None
                                                        } else {
                                                            ActiveOverlay::ContextBreakdown
                                                        };
                                                        cx.notify();
                                                    }))
                                                    .child(render_progress_ring(
                                                        smooth_ctx_ratio,
                                                        15.0,
                                                        2.0,
                                                        context_ring_color(ratio),
                                                        if is_dark {
                                                            Hsla::white().opacity(0.14)
                                                        } else {
                                                            Hsla::black().opacity(0.14)
                                                        },
                                                    )),
                                            )
                                        },
                                    )
                                    .child(if is_streaming {
                                        div()
                                            .id("composer-stop-btn")
                                            .cursor_pointer()
                                            .w(px(28.0))
                                            .h(px(28.0))
                                            .rounded_full()
                                            .bg(if is_dark {
                                                rgb_hex(0xEDEDEB)
                                            } else {
                                                rgb_hex(0x181A1C)
                                            })
                                            .hover(|s| s.opacity(0.88))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(sess) = &this.session {
                                                    sess.cancel_turn();
                                                    this.poll_session(cx);
                                                }
                                            }))
                                            .child(
                                                Icon::new(IconName::Square)
                                                    .size(px(11.0))
                                                    .text_color(if is_dark {
                                                        rgb_hex(0x141517)
                                                    } else {
                                                        Hsla::white()
                                                    }),
                                            )
                                    } else {
                                        div()
                                            .id("composer-send-btn")
                                            .cursor_pointer()
                                            .w(px(28.0))
                                            .h(px(28.0))
                                            .rounded_full()
                                            .bg(if is_dark {
                                                rgb_hex(0xEDEDEB)
                                            } else {
                                                rgb_hex(0x181A1C)
                                            })
                                            .hover(|s| s.opacity(0.88))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_composer(false, window, cx);
                                            }))
                                            .child(
                                                Icon::new(IconName::ArrowUp)
                                                    .size(px(13.5))
                                                    .text_color(if is_dark {
                                                        rgb_hex(0x141517)
                                                    } else {
                                                        Hsla::white()
                                                    }),
                                            )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Reference Screenshot 11.19.21 PM Subagents & Background Jobs Dock fused above the composer!
    /// Clicking any worker card navigates directly into that subagent's live Worker Inspector.
    fn render_subagent_dock_above_composer(
        &self,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let workers = &self.snapshot.subagents;
        let total = workers.len();
        let done = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Completed)
            .count();
        let prog_ratio = done as f32 / total.max(1) as f32;
        let smooth_prog_ratio = spring_f32(
            ("agent-sub-prog", self.pane_id.0.as_u128() as u64),
            prog_ratio,
            progress_spring(),
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        div()
            .rounded(px(11.0))
            .bg(if is_dark {
                rgb_hex(0x121315).opacity(0.88)
            } else {
                Hsla::black().opacity(0.04)
            })
            .border_1()
            .border_color(if is_dark {
                Hsla::white().opacity(0.09)
            } else {
                Hsla::black().opacity(0.10)
            })
            .p(px(7.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            // Side-by-side worker cards (clicking enters subagent inspector!)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(7.0))
                    .children(workers.iter().enumerate().map(|(idx, w)| {
                        let wid = w.id.clone();
                        let inspected =
                            self.inspecting_worker_id.as_deref() == Some(w.id.as_str());
                        let is_highlighted = inspected || (self.inspecting_worker_id.is_none() && idx == 0);
                        let is_running = w.status == AgentToolStatus::Running;
                        let is_failed = w.status == AgentToolStatus::Failed;

                        let card_border = if is_highlighted {
                            rgb_hex(0xC99E57).opacity(0.68)
                        } else if is_failed {
                            rgb_hex(0xEF6A70).opacity(0.50)
                        } else if is_dark {
                            Hsla::white().opacity(0.09)
                        } else {
                            Hsla::black().opacity(0.10)
                        };
                        let summary_line = w
                            .current_tool
                            .as_ref()
                            .map(|ct| {
                                let args = w.current_tool_args.as_deref().unwrap_or("");
                                format!("{ct} {args}").trim().to_string()
                            })
                            .or_else(|| w.last_intent.clone())
                            .or_else(|| {
                                w.final_output
                                    .as_deref()
                                    .and_then(|s| s.lines().next())
                                    .map(str::to_string)
                            })
                            .or_else(|| w.recent_output.last().cloned())
                            .unwrap_or_else(|| w.task_prompt.clone());

                        let meta_right = if w.duration_ms > 0 {
                            format!("{}/{}", format_duration_ms(w.duration_ms), w.tool_count)
                        } else {
                            format!("{} tools", w.tool_count)
                        };

                        div()
                            .id(SharedString::from(format!("dock-subagent-{}", w.id)))
                            .cursor_pointer()
                            .flex_1()
                            .min_w(px(220.0))
                            .px(px(10.0))
                            .py(px(7.5))
                            .rounded(px(8.5))
                            .bg(if inspected {
                                rgb_hex(0xC99E57).opacity(0.10)
                            } else if is_dark {
                                Hsla::white().opacity(0.03)
                            } else {
                                Hsla::white().opacity(0.65)
                            })
                            .border_1()
                            .border_color(card_border)
                            .hover(|s| s.bg(rgb_hex(0xC99E57).opacity(0.12)))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.inspecting_worker_id =
                                    if this.inspecting_worker_id.as_deref() == Some(&wid) {
                                        None
                                    } else {
                                        Some(wid.clone())
                                    };
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(if is_running {
                                                render_working_ring(self.anim_phase, 11.5)
                                            } else {
                                                Icon::new(if is_failed {
                                                    IconName::CircleX
                                                } else {
                                                    subagent_role_icon(&w.agent_role)
                                                })
                                                .size(px(12.0))
                                                .text_color(if is_failed {
                                                    rgb_hex(0xF27983)
                                                } else {
                                                    rgb_hex(0x5EB878)
                                                })
                                                .into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(11.8))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(tokens.text)
                                                    .child(w.description.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_family("Menlo")
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .child(meta_right),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(summary_line),
                            )
                    })),
            )
            // Bottom micro progress line + `✓ N` collapse button (matching Screenshot 11.19.21 PM!)
            .child(
                div()
                    .px(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(2.5))
                            .rounded_full()
                            .bg(Hsla::white().opacity(0.08))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(smooth_prog_ratio.max(0.08)))
                                    .rounded_full()
                                    .bg(if done == total {
                                        rgb_hex(0x5EB878)
                                    } else {
                                        rgb_hex(0xE8B968)
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("dock-subagent-collapse")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .text_size(px(10.5))
                            .font_family(tokens.ui_mono.clone())
                            .text_color(rgb_hex(0x5EB878))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workers_dock_expanded = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Check).size(px(10.5)))
                            .child(format!("{done}")),
                    ),
            )
            .into_any_element()
    }

    // ── Upgraded Unified Model & Provider Selector + Sailry Effort Slider ───

    #[allow(clippy::too_many_arguments)]
    fn render_model_and_provider_popover(
        &self,
        model_opt: Option<&AgentConfigOption>,
        thinking_opt: Option<&AgentConfigOption>,
        active_model_raw: &str,
        active_model_label: &str,
        active_prov_name: &'static str,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = cx.theme().popover;
        let fallback_levels = ["off", "low", "medium", "high", "xhigh"];
        let effort_choices: Vec<(String, String)> = thinking_opt
            .map(|o| {
                o.options
                    .iter()
                    .map(|c| (c.value.clone(), c.name.clone()))
                    .collect()
            })
            .filter(|v: &Vec<_>| !v.is_empty())
            .unwrap_or_else(|| {
                fallback_levels
                    .iter()
                    .map(|s| ((*s).to_string(), (*s).to_string()))
                    .collect()
            });
        let think_id = thinking_opt
            .map(|o| o.id.clone())
            .unwrap_or_else(|| "thinking".to_string());
        let cur_think = self
            .local_thinking_override
            .clone()
            .or_else(|| thinking_opt.map(|o| o.current_value.clone()))
            .unwrap_or_else(|| "high".to_string());
        let step_idx = effort_choices
            .iter()
            .position(|(v, _)| v.eq_ignore_ascii_case(&cur_think))
            .unwrap_or(effort_choices.len().saturating_sub(2));
        let (effort_fg, effort_bg) = thinking_effort_colors(&cur_think);
        let default_effort = effort_choices
            .get(effort_choices.len() / 2)
            .map(|(v, _)| v.clone())
            .unwrap_or_else(|| "medium".to_string());
        let tid_reset = think_id.clone();
        let pane_key = self.pane_id.0.as_u128() as u64;
        let step_ratio = if effort_choices.len() <= 1 {
            0.0
        } else {
            step_idx as f32 / (effort_choices.len() - 1) as f32
        };
        let target_ratio = self.thinking_drag_ratio.unwrap_or(step_ratio);
        let is_dragging_effort = self.thinking_drag_ratio.is_some();
        let visual_ratio = spring_f32(
            ("agent-think-ratio", pane_key),
            target_ratio,
            slider_spring(is_dragging_effort),
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let filter_key = self
            .selected_provider_filter
            .as_deref()
            .unwrap_or("all");
        let list_enter_t = sample_enter(
            SharedString::from(format!("agent-mdl-list-{pane_key}-{filter_key}")),
            135,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let query = self.model_search_input.read(cx).value().trim().to_ascii_lowercase();
        let active_provider_filter = self.selected_provider_filter.as_deref();

        // Collect all models grouped by provider
        let model_cfg_id = model_opt
            .map(|o| o.id.clone())
            .unwrap_or_else(|| "model".to_string());
        let cur_model_val = model_opt
            .map(|o| o.current_value.as_str())
            .unwrap_or(active_model_raw);

        struct ModelRowInfo {
            value: String,
            name: String,
            slug: String,
            prov_key: String,
            prov_name: &'static str,
            prov_col: Hsla,
            badges: Vec<String>,
            active: bool,
        }

        let mut all_rows: Vec<ModelRowInfo> = Vec::new();
        let mut provider_counts: BTreeMap<String, (&'static str, &'static str, Hsla, usize)> =
            BTreeMap::new();

        if let Some(mo) = model_opt {
            for choice in &mo.options {
                let (pkey, pname, pmono, pcol) = infer_provider_meta(&choice.value);
                let slug = choice
                    .value
                    .rsplit('/')
                    .next()
                    .unwrap_or(&choice.value)
                    .to_string();
                let entry = provider_counts
                    .entry(pkey.clone())
                    .or_insert((pname, pmono, pcol, 0));
                entry.3 += 1;
                let ctx_win = self
                    .snapshot
                    .model_context_windows
                    .get(&choice.value)
                    .copied()
                    .or_else(|| self.snapshot.model_context_windows.get(&slug).copied());
                let mut badges: Vec<String> = infer_model_badges(&choice.value, &choice.name)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                if let Some(cw) = ctx_win
                    && cw > 0
                {
                    badges.push(format_tokens(cw));
                }
                all_rows.push(ModelRowInfo {
                    value: choice.value.clone(),
                    name: choice.name.clone(),
                    slug,
                    prov_key: pkey,
                    prov_name: pname,
                    prov_col: pcol,
                    badges,
                    active: choice.value == cur_model_val,
                });
            }
        }

        let total_models = all_rows.len();
        let filtered: Vec<ModelRowInfo> = all_rows
            .into_iter()
            .filter(|m| {
                let prov_ok =
                    active_provider_filter.is_none_or(|pf| m.prov_key.eq_ignore_ascii_case(pf));
                let query_ok = query.is_empty()
                    || m.name.to_ascii_lowercase().contains(&query)
                    || m.value.to_ascii_lowercase().contains(&query)
                    || m.prov_name.to_ascii_lowercase().contains(&query);
                prov_ok && query_ok
            })
            .collect();

        // Group filtered models by provider name for crisp section headers
        let mut grouped: BTreeMap<String, Vec<ModelRowInfo>> = BTreeMap::new();
        for m in filtered {
            grouped.entry(m.prov_name.to_string()).or_default().push(m);
        }

        let surface_subtle = if is_dark {
            Hsla::white().opacity(0.04)
        } else {
            Hsla::black().opacity(0.035)
        };
        let border_subtle = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.09)
        };
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.06)
        };

        let mut grouped_sections: Vec<AnyElement> = Vec::with_capacity(grouped.len());
        for (prov_title, rows) in grouped {
            let group_count = rows.len();
            let mut row_els: Vec<AnyElement> = Vec::with_capacity(group_count);
            for m in rows {
                let cid = model_cfg_id.clone();
                let val = m.value.clone();
                row_els.push(
                    div()
                        .id(SharedString::from(format!("mdl-{}", m.value)))
                        .cursor_pointer()
                        .px(px(8.5))
                        .py(px(6.5))
                        .rounded(px(8.5))
                        .bg(if m.active {
                            m.prov_col.opacity(0.16)
                        } else {
                            Hsla::transparent_black()
                        })
                        .border_1()
                        .border_color(if m.active {
                            m.prov_col.opacity(0.50)
                        } else {
                            Hsla::transparent_black()
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(9.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(sess) = &this.session {
                                sess.set_config_option(&cid, &val);
                                this.poll_session(cx);
                            }
                            this.overlay = ActiveOverlay::None;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.5))
                                .child(
                                    div()
                                        .w(px(24.0))
                                        .h(px(24.0))
                                        .rounded(px(6.5))
                                        .flex_shrink_0()
                                        .bg(m.prov_col.opacity(0.16))
                                        .border_1()
                                        .border_color(m.prov_col.opacity(0.36))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(render_provider_svg(&m.value, 13.5, m.prov_col)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.8))
                                                .font_weight(if m.active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(tokens.text)
                                                .child(m.name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.8))
                                                .text_color(tokens.text_faint)
                                                .child(m.slug),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .children(m.badges.into_iter().map(|b| {
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(surface_subtle)
                                        .border_1()
                                        .border_color(border_subtle)
                                        .text_size(px(9.2))
                                        .text_color(tokens.text_muted)
                                        .child(b)
                                }))
                                .when(m.active, |r| {
                                    r.child(
                                        Icon::new(IconName::Check)
                                            .size(px(12.5))
                                            .text_color(m.prov_col),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            grouped_sections.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .px(px(5.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(9.8))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_faint)
                            .child(prov_title.to_uppercase())
                            .child(format!("{group_count}")),
                    )
                    .children(row_els)
                    .into_any_element(),
            );
        }
        let grouped_empty = grouped_sections.is_empty();

        let card = div()
            .id("agent-model-provider-popover")
            .w(px(470.0))
            .max_h(px(540.0))
            .rounded(px(15.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .p(px(13.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // 1. Top Header: Model & Provider + Active Summary + Close
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::Cpu)
                                    .size(px(14.0))
                                    .text_color(rgb_hex(0x8AC5BD)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.8))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Model & Provider"),
                            )
                            .child(
                                div()
                                    .px(px(6.5))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(surface_subtle)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_muted)
                                    .child(format!("{active_prov_name} · {active_model_label}")),
                            ),
                    )
                    .child(
                        Button::new("mdl-pop-close")
                            .icon(IconName::X)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.notify();
                            })),
                    ),
            )
            // 2. Sailry Tactile Thinking Effort Card
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(11.0))
                    .bg(surface_subtle)
                    .border_1()
                    .border_color(border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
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
                                        Icon::new(
                                            if cur_think.eq_ignore_ascii_case("xhigh")
                                                || cur_think.eq_ignore_ascii_case("max")
                                            {
                                                IconName::Flame
                                            } else {
                                                IconName::Zap
                                            },
                                        )
                                        .size(px(12.5))
                                        .text_color(effort_fg),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text_muted)
                                            .child("Thinking Effort"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.5))
                                            .py(px(1.0))
                                            .rounded(px(5.0))
                                            .bg(effort_bg)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(effort_fg)
                                            .child(cur_think.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("effort-reset-btn")
                                    .cursor_pointer()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thinking_drag_ratio = None;
                                        this.apply_thinking_level(&tid_reset, &default_effort, cx);
                                    }))
                                    .child(Icon::new(IconName::RotateCcw).size(px(10.5)))
                                    .child("Reset"),
                            ),
                    )
                    .child({
                        let bounds_measure = Rc::clone(&self.thinking_slider_bounds);
                        let bounds_click = Rc::clone(&self.thinking_slider_bounds);
                        let bounds_tracker = canvas(
                            move |bounds, _window, _cx| {
                                let w = f32::from(bounds.size.width);
                                if w > 1.0 {
                                    bounds_measure.set((f32::from(bounds.origin.x), w));
                                }
                            },
                            |_bounds, _, _window, _cx| {},
                        )
                        .size_full()
                        .absolute()
                        .top_0()
                        .left_0();

                        let levels_down: Vec<String> =
                            effort_choices.iter().map(|(v, _)| v.clone()).collect();
                        let levels_drag = levels_down.clone();
                        let tid_down = think_id.clone();
                        let tid_drag = think_id.clone();

                        div()
                            .id(("thinking-effort-slider", pane_key))
                            .relative()
                            .w_full()
                            .h(px(34.0))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    let (ox, w) = bounds_click.get();
                                    if w > 1.0 && !levels_down.is_empty() {
                                        let ratio = effort_slider_ratio_from_x(
                                            f32::from(ev.position.x),
                                            ox,
                                            w,
                                        );
                                        this.thinking_drag_ratio = Some(ratio);
                                        let idx =
                                            effort_index_for_ratio(ratio, levels_down.len());
                                        if let Some(next_val) = levels_down.get(idx) {
                                            this.apply_thinking_level(&tid_down, next_val, cx);
                                        }
                                    }
                                }),
                            )
                            .on_drag(ThinkingSliderDrag { pane_key }, |_, _, _, cx| {
                                cx.new(|_| EmptyView)
                            })
                            .on_drag_move::<ThinkingSliderDrag>(cx.listener(
                                move |this, ev: &DragMoveEvent<ThinkingSliderDrag>, _, cx| {
                                    if ev.drag(cx).pane_key != pane_key || levels_drag.is_empty() {
                                        return;
                                    }
                                    let ratio = effort_slider_ratio_from_x(
                                        f32::from(ev.event.position.x),
                                        f32::from(ev.bounds.origin.x),
                                        f32::from(ev.bounds.size.width),
                                    );
                                    this.thinking_drag_ratio = Some(ratio);
                                    let idx = effort_index_for_ratio(ratio, levels_drag.len());
                                    if let Some(next_val) = levels_drag.get(idx) {
                                        this.apply_thinking_level(&tid_drag, next_val, cx);
                                    } else {
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.thinking_drag_ratio = None;
                                    cx.notify();
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.thinking_drag_ratio = None;
                                    cx.notify();
                                }),
                            )
                            .child(bounds_tracker)
                            .child(render_sailry_effort_track(
                                step_idx,
                                effort_choices.len(),
                                visual_ratio,
                                is_dragging_effort,
                                &cur_think,
                                self.anim_phase,
                                is_dark,
                            ))
                    })
                    .child(
                        div()
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .children(effort_choices.into_iter().enumerate().map(|(i, (val, _))| {
                                let active = i == step_idx;
                                let tid = think_id.clone();
                                let v_click = val.clone();
                                div()
                                    .id(("effort-lbl", i))
                                    .cursor_pointer()
                                    .px(px(3.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .text_size(px(10.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active {
                                        effort_fg
                                    } else {
                                        tokens.text_faint
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thinking_drag_ratio = None;
                                        this.apply_thinking_level(&tid, &v_click, cx);
                                    }))
                                    .child(val)
                            })),
                    ),
            )
            // 3. Search Bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .child(
                                Input::new(&self.model_search_input)
                                    .small()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(12.5))
                                            .text_color(tokens.text_muted),
                                    ),
                            ),
                    ),
            )
            // 4. Visual Provider Selector Rail (Colored Monogram Chips + Model Count!)
            .when(!provider_counts.is_empty(), |el| {
                let all_active = active_provider_filter.is_none();
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id("prov-chip-all")
                                .cursor_pointer()
                                .h(px(25.0))
                                .px(px(9.0))
                                .rounded(px(7.0))
                                .bg(if all_active {
                                    rgb_hex(0x4C847E).opacity(0.28)
                                } else {
                                    surface_subtle
                                })
                                .border_1()
                                .border_color(if all_active {
                                    rgb_hex(0x8AC5BD).opacity(0.55)
                                } else {
                                    border_subtle
                                })
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.0))
                                .font_weight(if all_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if all_active {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_provider_filter = None;
                                    cx.notify();
                                }))
                                .child("All")
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.5))
                                        .text_color(tokens.text_faint)
                                        .child(format!("{total_models}")),
                                ),
                        )
                        .children(provider_counts.into_iter().map(
                            |(pkey, (pname, _pmono, pcol, count))| {
                                let active = active_provider_filter
                                    .is_some_and(|pf| pf.eq_ignore_ascii_case(&pkey));
                                let pk_click = pkey.clone();
                                div()
                                    .id(SharedString::from(format!("prov-chip-{pkey}")))
                                    .cursor_pointer()
                                    .h(px(25.0))
                                    .pl(px(5.0))
                                    .pr(px(8.0))
                                    .rounded(px(7.0))
                                    .bg(if active {
                                        pcol.opacity(0.20)
                                    } else {
                                        surface_subtle
                                    })
                                    .border_1()
                                    .border_color(if active {
                                        pcol.opacity(0.60)
                                    } else {
                                        border_subtle
                                    })
                                    .hover(move |s| s.bg(pcol.opacity(0.14)))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.5))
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
                                        this.selected_provider_filter = if this
                                            .selected_provider_filter
                                            .as_deref()
                                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&pk_click))
                                        {
                                            None
                                        } else {
                                            Some(pk_click.clone())
                                        };
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .w(px(17.0))
                                            .h(px(17.0))
                                            .rounded(px(4.5))
                                            .bg(pcol.opacity(0.18))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(render_provider_svg(&pkey, 10.5, pcol)),
                                    )
                                    .child(pname)
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(tokens.text_faint)
                                            .child(format!("{count}")),
                                    )
                            },
                        )),
                )
            })
            // 5. Grouped Scrollable Model List
            .child(
                div()
                    .id("agent-model-list-scroll")
                    .flex_1()
                    .min_h(px(110.0))
                    .max_h(px(230.0))
                    .overflow_y_scrollbar()
                    .opacity(list_enter_t)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .when(model_opt.is_none(), |el| {
                        el.child(
                            div()
                                .py(px(16.0))
                                .px(px(10.0))
                                .rounded(px(9.0))
                                .bg(surface_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .text_size(px(11.5))
                                .text_color(tokens.text_muted)
                                .child(render_working_ring(self.anim_phase, 13.0))
                                .child("Loading available models from OMP…"),
                        )
                    })
                    .when(model_opt.is_some() && grouped_empty, |el| {
                        el.child(
                            div()
                                .py(px(16.0))
                                .px(px(10.0))
                                .text_size(px(11.5))
                                .text_color(tokens.text_muted)
                                .child("No models match your search or provider filter."),
                        )
                    })
                    .children(grouped_sections),
            )
            // 6. Footer: Configure Providers & Tiers shortcut
            .child(
                div()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.2))
                            .text_color(tokens.text_faint)
                            .child("Synced live with OMP session"),
                    )
                    .child(
                        div()
                            .id("mdl-pop-open-settings")
                            .cursor_pointer()
                            .px(px(7.0))
                            .py(px(2.5))
                            .rounded(px(5.5))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.8))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb_hex(0x8AC5BD))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.emit(AgentPaneEvent::OpenAgentSettings);
                                cx.notify();
                            }))
                            .child("Providers & Tiers")
                            .child(Icon::new(IconName::ArrowRight).size(px(10.5))),
                    ),
            );

        if hero_mode {
            div()
                .absolute()
                .top(px(68.0 - (1.0 - open_t) * 10.0))
                .left_0()
                .right_0()
                .px(px(24.0))
                .opacity(open_t)
                .flex()
                .justify_center()
                .child(card)
                .into_any_element()
        } else {
            let col_max_w = cx
                .global::<AppThemeState>()
                .settings
                .agent_transcript_width
                .max_width_px();
            div()
                .absolute()
                .bottom(px(116.0 - (1.0 - open_t) * 10.0))
                .left_0()
                .right_0()
                .px(px(22.0))
                .opacity(open_t)
                .child(
                    div()
                        .w_full()
                        .when_some(col_max_w, |d, mw| d.max_w(px(mw)))
                        .mx_auto()
                        .flex()
                        .justify_start()
                        .child(card),
                )
                .into_any_element()
        }
    }

    /// Stacked multi-color OMP Context Breakdown Popover modeled directly on original TermEmu's
    /// `ContextBreakdown` modal (hero token readout, live auto-compaction headroom, and
    /// itemized color-coded slices).
    fn render_context_breakdown_popover(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = cx.theme().popover;
        let u = &self.snapshot.usage;
        let ratio = u.context_ratio();
        let (comp_en, comp_pct, comp_res) = self.omp_compaction_cfg;
        let breakdown = compute_context_breakdown(&self.snapshot, comp_en, comp_pct, comp_res);
        let border_subtle = if is_dark {
            Hsla::white().opacity(0.08)
        } else {
            Hsla::black().opacity(0.09)
        };
        let slice_color = |role: ContextSliceRole| -> Hsla {
            match role {
                ContextSliceRole::SystemAndCache => rgb_hex(0x38BDF8),
                ContextSliceRole::Conversation => rgb_hex(0x5EB878),
                ContextSliceRole::Reasoning => rgb_hex(0xC084FC),
                ContextSliceRole::Tools => rgb_hex(0xF59E0B),
                ContextSliceRole::CompactionReserve => rgb_hex(0xF27983).opacity(0.75),
                ContextSliceRole::FreeSpace => {
                    if is_dark {
                        Hsla::white().opacity(0.14)
                    } else {
                        Hsla::black().opacity(0.12)
                    }
                }
            }
        };

        let bar_segments: Vec<AnyElement> = breakdown
            .slices
            .iter()
            .filter(|s| s.role != ContextSliceRole::FreeSpace && s.tokens > 0)
            .map(|s| {
                let frac = (s.percent / 100.0).clamp(0.008, 1.0);
                div()
                    .h_full()
                    .w(relative(frac))
                    .bg(slice_color(s.role))
                    .into_any_element()
            })
            .collect();

        let auto_compact_line = match (
            breakdown.tokens_before_auto_compact,
            breakdown.auto_compact_label.as_ref(),
        ) {
            (Some(left), Some(lbl)) => {
                format!("{} left before auto-compaction at {lbl}", format_tokens(left))
            }
            _ => "Auto-compaction off".to_string(),
        };
        let subagent_tokens: u64 = self.snapshot.subagents.iter().map(|w| w.tokens).sum();

        let col_max_w = cx
            .global::<AppThemeState>()
            .settings
            .agent_transcript_width
            .max_width_px();
        let card = div()
            .id("agent-context-popover")
            .w(px(356.0))
            .rounded(px(13.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .p(px(13.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                                Icon::new(IconName::Gauge)
                                    .size(px(13.5))
                                    .text_color(context_ring_color(ratio)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.2))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Context Window"),
                            ),
                    )
                    .child(
                        Button::new("ctx-pop-close")
                            .icon(IconName::X)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.notify();
                            })),
                    ),
            )
            // Hero token readout + auto-compaction headroom + 8px multi-color stacked bar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(12.2))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(format!(
                                        "{} of {} · {}",
                                        format_tokens(breakdown.used_tokens),
                                        format_tokens(breakdown.context_window),
                                        format_context_percent(u),
                                    )),
                            )
                            .when(u.cost_usd > 0.0, |el| {
                                el.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .text_color(rgb_hex(0x8AC5BD))
                                        .child(format!("${:.4}", u.cost_usd)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.8))
                            .text_color(tokens.text_muted)
                            .child(auto_compact_line),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(8.0))
                            .rounded_full()
                            .bg(if is_dark {
                                Hsla::white().opacity(0.08)
                            } else {
                                Hsla::black().opacity(0.08)
                            })
                            .border_1()
                            .border_color(border_subtle)
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .children(bar_segments),
                    ),
            )
            // Itemized color-coded slice rows
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .children(breakdown.slices.iter().map(|s| {
                        let is_free = s.role == ContextSliceRole::FreeSpace;
                        let pct_txt = if s.percent > 0.0 && s.percent < 1.0 {
                            format!("{:.1}%", s.percent)
                        } else {
                            format!("{:.0}%", s.percent)
                        };
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.5))
                                    .child(
                                        div()
                                            .w(px(7.5))
                                            .h(px(7.5))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(slice_color(s.role)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(if is_free {
                                                tokens.text_faint
                                            } else {
                                                tokens.text_muted
                                            })
                                            .child(s.label.clone()),
                                    )
                                    .when_some(s.detail.clone(), |el, det| {
                                        el.child(
                                            div()
                                                .text_size(px(9.8))
                                                .text_color(tokens.text_faint)
                                                .child(format!("({det})")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.8))
                                    .text_color(if is_free {
                                        tokens.text_faint
                                    } else {
                                        tokens.text
                                    })
                                    .child(format!("{} · {pct_txt}", format_tokens(s.tokens))),
                            )
                    }))
                    .when(u.input_tokens > 0 || u.output_tokens > 0 || subagent_tokens > 0, |el| {
                        let mut parts = Vec::new();
                        if u.input_tokens > 0 || u.output_tokens > 0 {
                            parts.push(format!(
                                "Total {} in · {} out",
                                format_tokens(u.input_tokens),
                                format_tokens(u.output_tokens)
                            ));
                        }
                        if subagent_tokens > 0 {
                            parts.push(format!("Subagents {}", format_tokens(subagent_tokens)));
                        }
                        el.child(
                            div()
                                .pt(px(3.0))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(parts.join(" · ")),
                        )
                    }),
            )
            .child(
                div()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("ctx-compact-now")
                            .label("Compact now (/compact)")
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                this.send_prompt_text("/compact", cx);
                            })),
                    )
                    .child(
                        Button::new("ctx-open-settings")
                            .label("Settings")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.emit(AgentPaneEvent::OpenAgentSettings);
                            })),
                    ),
            );

        div()
            .absolute()
            .bottom(px(142.0 - (1.0 - open_t) * 10.0))
            .left_0()
            .right_0()
            .px(px(22.0))
            .opacity(open_t)
            .child(
                div()
                    .w_full()
                    .when_some(col_max_w, |d, mw| d.max_w(px(mw)))
                    .mx_auto()
                    .flex()
                    .justify_end()
                    .child(card),
            )
            .into_any_element()
    }

    fn render_slash_popover(
        &self,
        commands: &[AgentSlashCommand],
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = cx.theme().popover;
        div()
            .id("agent-slash-popover")
            .absolute()
            .left_0()
            .bottom(px(108.0 - (1.0 - open_t) * 8.0))
            .opacity(open_t)
            .w(px(340.0))
            .max_h(px(210.0))
            .overflow_y_scrollbar()
            .rounded(px(12.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(commands.iter().take(10).map(|cmd| {
                let fill_cmd = format!("/{} ", cmd.name);
                div()
                    .id(SharedString::from(format!("slash-{}", cmd.name)))
                    .cursor_pointer()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .hover(|s| {
                        s.bg(if tokens.is_dark {
                            Hsla::white().opacity(0.08)
                        } else {
                            Hsla::black().opacity(0.06)
                        })
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.composer
                            .update(cx, |st, cx| st.set_value(fill_cmd.clone(), window, cx));
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font_family("Menlo")
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb_hex(0x8AC5BD))
                            .child(format!("/{}", cmd.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(cmd.description.clone()),
                    )
            }))
            .into_any_element()
    }

    // ── Floating Opaque LayerFS & Ephemeral Sandbox Workspace Popover ────────

    fn render_workspace_popover(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = cx.theme().popover;
        let infra = &self.isolation_infra;

        div()
            .id("agent-workspace-popover")
            .absolute()
            .top(px(40.0 - (1.0 - open_t) * 8.0))
            .right(px(14.0))
            .opacity(open_t)
            .w(px(360.0))
            .rounded(px(13.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .p(px(13.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(
                                Icon::new(IconName::Layers)
                                    .size(px(13.5))
                                    .text_color(rgb_hex(0x8AC5BD)),
                            )
                            .child("LayerFS & Ephemeral Sandbox"),
                    )
                    .child(
                        Button::new("ws-pop-close")
                            .icon(IconName::X)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .p(px(9.0))
                    .rounded(px(9.0))
                    .bg(if tokens.is_dark {
                        Hsla::white().opacity(0.04)
                    } else {
                        Hsla::black().opacity(0.04)
                    })
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(if let Some(ws) = &self.layerfs_workspace {
                                format!("Isolated LayerFS · {} ({})", ws.project, ws.branch)
                            } else {
                                "Direct Checkout (unisolated)".to_string()
                            }),
                    )
                    .child(
                        div()
                            .font_family("Menlo")
                            .text_size(px(10.5))
                            .text_color(tokens.text_muted)
                            .truncate()
                            .child(self.cwd.to_string_lossy().into_owned()),
                    ),
            )
            .child(if let Some(ws) = &self.layerfs_workspace {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .when(!ws.changed_files.is_empty(), |el| {
                        el.child(
                            div()
                                .max_h(px(90.0))
                                .overflow_y_scrollbar()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(ws.changed_files.iter().take(12).map(|f| {
                                    div()
                                        .font_family("Menlo")
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_muted)
                                        .child(format!("{} {}", f.change, f.path))
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                Button::new("lfs-status")
                                    .label("Status")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_layerfs_status(cx);
                                    })),
                            )
                            .child(
                                Button::new("lfs-commit")
                                    .label("Commit")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_layerfs_workspace(cx);
                                    })),
                            )
                            .child(
                                Button::new("lfs-publish")
                                    .label("Publish → main")
                                    .xsmall()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.publish_layerfs_branch(cx);
                                    })),
                            )
                            .child(
                                Button::new("lfs-unmount")
                                    .label("Unmount")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.unmount_layerfs_workspace(cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        Button::new("lfs-mount-now")
                            .label(if self.layerfs_busy {
                                "Mounting…"
                            } else {
                                "Fork & Mount LayerFS Workspace"
                            })
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mount_layerfs_workspace(cx);
                            })),
                    )
                    .into_any_element()
            })
            .child(
                div()
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(render_infra_status_row(
                        "layerfs CLI",
                        infra.layerfs_fully_ready(),
                        if infra.layerfs_fully_ready() {
                            "Ready (auto-mount enabled)"
                        } else if infra.layerfs_binary.is_some()
                            && infra.layerfs_daemon_binary.is_none()
                        {
                            "Daemon missing — click Install"
                        } else if infra.layerfs_binary.is_some() {
                            "Initializing home…"
                        } else {
                            "Not installed"
                        },
                        (!infra.layerfs_fully_ready()
                            && (infra.layerfs_binary.is_none()
                                || infra.layerfs_daemon_binary.is_none()))
                        .then_some(LAYERFS_INSTALL_CMD),
                        tokens,
                        cx,
                    ))
                    .child(render_infra_status_row(
                        "ephemeral-sandbox",
                        infra.sandbox_gateway_running,
                        if infra.sandbox_gateway_running {
                            "Gateway running (127.0.0.1:7878)"
                        } else if infra.sandbox_installed() {
                            if infra.docker_running {
                                "CLI installed · Auto-starting gateway…"
                            } else {
                                "CLI installed · Start Docker Desktop"
                            }
                        } else {
                            "Not installed"
                        },
                        (!infra.sandbox_installed()).then_some(EPHEMERAL_SANDBOX_INSTALL_CMD),
                        tokens,
                        cx,
                    )),
            )
            .when_some(self.layerfs_feedback.clone(), |el, (msg, is_err)| {
                el.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if is_err {
                            rgb_hex(0xFCA5A5)
                        } else {
                            rgb_hex(0x8AC5BD)
                        })
                        .child(msg),
                )
            })
            .into_any_element()
    }

    // ── Floating Opaque MCP Drawer ───────────────────────────────────────────

    fn render_mcp_drawer(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = cx.theme().popover;
        let servers: Vec<McpServerEntry> = self.snapshot.active_mcp_servers.clone();
        let mcp_warn_count = self.snapshot.startup_warnings.len();
        let pane_key = self.pane_id.0.as_u128() as u64;
        let add_form_reveal = smooth_reveal(
            ("agent-mcp-add-reveal", pane_key),
            self.mcp_add_open,
            window,
            cx,
            |_window, cx| {
                div()
                    .p(px(9.0))
                    .rounded(px(9.0))
                    .bg(if tokens.is_dark {
                        Hsla::white().opacity(0.05)
                    } else {
                        Hsla::black().opacity(0.04)
                    })
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .children(
                                [
                                    NewMcpTransportKind::Stdio,
                                    NewMcpTransportKind::Http,
                                    NewMcpTransportKind::Sse,
                                ]
                                .into_iter()
                                .map(|k| {
                                    let active = self.mcp_new_transport == k;
                                    div()
                                        .id(SharedString::from(format!("mcp-t-{}", k.wire_str())))
                                        .cursor_pointer()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(if active {
                                            tokens.accent.opacity(0.24)
                                        } else {
                                            Hsla::transparent_black()
                                        })
                                        .text_size(px(10.5))
                                        .text_color(if active {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mcp_new_transport = k;
                                            cx.notify();
                                        }))
                                        .child(k.label())
                                }),
                            ),
                    )
                    .child(Input::new(&self.mcp_name_input).xsmall())
                    .child(Input::new(&self.mcp_target_input).xsmall())
                    .child(
                        div().flex().justify_end().child(
                            Button::new("mcp-save-btn")
                                .label("Save & Attach")
                                .xsmall()
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_new_mcp(window, cx);
                                })),
                        ),
                    )
                    .into_any_element()
            },
        );

        div()
            .id("agent-mcp-drawer")
            .absolute()
            .top(px(40.0 - (1.0 - open_t) * 8.0))
            .right(px(14.0))
            .opacity(open_t)
            .w(px(360.0))
            .max_h(px(420.0))
            .rounded(px(13.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .p(px(13.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(
                                Icon::new(IconName::Plug)
                                    .size(px(13.5))
                                    .text_color(rgb_hex(0x8AC5BD)),
                            )
                            .child(format!("MCP Servers ({})", servers.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new("mcp-add-toggle")
                                    .icon(IconName::Plus)
                                    .label("Add")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mcp_add_open = !this.mcp_add_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mcp-close-drawer")
                                    .icon(IconName::X)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.overlay = ActiveOverlay::None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when(mcp_warn_count > 0, |el| {
                let first = self
                    .snapshot
                    .startup_warnings
                    .first()
                    .cloned()
                    .unwrap_or_default();
                el.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(8.0))
                        .bg(rgb_hex(0xF59E0B).opacity(0.14))
                        .border_1()
                        .border_color(rgb_hex(0xF59E0B).opacity(0.35))
                        .text_size(px(10.5))
                        .text_color(rgb_hex(0xFCD34D))
                        .child(first),
                )
            })
            .when_some(add_form_reveal, |el, form| el.child(form))
            .child(
                div()
                    .id("mcp-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .max_h(px(230.0))
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .when(servers.is_empty(), |el| {
                        el.child(
                            div()
                                .py(px(10.0))
                                .text_size(px(11.5))
                                .text_color(tokens.text_muted)
                                .child("No MCP servers detected. Enable LayerFS / Ephemeral Sandbox MCP in Settings → Agent or add one above."),
                        )
                    })
                    .children(servers.into_iter().map(|srv| {
                        let name_toggle = srv.name.clone();
                        let name_del = srv.name.clone();
                        let is_custom = srv.source == "TermEmu settings";
                        div()
                            .id(SharedString::from(format!("mcp-item-{}", srv.name)))
                            .px(px(9.0))
                            .py(px(6.5))
                            .rounded(px(8.0))
                            .bg(if tokens.is_dark {
                                Hsla::white().opacity(0.04)
                            } else {
                                Hsla::black().opacity(0.035)
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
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
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .truncate()
                                                    .child(srv.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .text_color(tokens.text_muted)
                                                    .child(srv.transport.kind_label()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family("Menlo")
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_muted)
                                            .truncate()
                                            .child(srv.source.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(is_custom, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!(
                                                "mcp-rm-{}",
                                                srv.name
                                            )))
                                            .icon(IconName::Trash)
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(AgentPaneEvent::RemoveCustomMcpServer {
                                                    name: name_del.clone(),
                                                });
                                            })),
                                        )
                                    })
                                    .child(
                                        Switch::new(SharedString::from(format!(
                                            "mcp-sw-{}",
                                            srv.name
                                        )))
                                        .checked(srv.enabled)
                                        .xsmall()
                                        .on_click(cx.listener(
                                            move |_, checked: &bool, _, cx| {
                                                cx.emit(AgentPaneEvent::ToggleMcpServer {
                                                    name: name_toggle.clone(),
                                                    enabled: *checked,
                                                });
                                            },
                                        )),
                                    ),
                            )
                    })),
            )
            .child(
                div()
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(tokens.text_muted)
                            .child("Reloads ACP session with MCP tools"),
                    )
                    .child(
                        Button::new("mcp-apply-reload")
                            .label("Apply")
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sync_mcp_servers_from_settings(true, cx);
                                this.overlay = ActiveOverlay::None;
                            })),
                    ),
            )
            .into_any_element()
    }

    fn relative_display_path(&self, raw: &str) -> String {
        let cleaned = strip_path_line_suffix(raw);
        let p = PathBuf::from(&cleaned);
        p.strip_prefix(&self.cwd)
            .map(|r| {
                let s = r.to_string_lossy().into_owned();
                if s.is_empty() { ".".to_string() } else { s }
            })
            .unwrap_or(cleaned)
    }

    fn resolve_path(&self, raw: &str) -> PathBuf {
        resolve_agent_path(&self.cwd, raw)
    }

    fn tool_preview_target(&self, tc: &AgentToolCall) -> Option<(PathBuf, bool)> {
        let mut candidates: Vec<String> = Vec::new();
        if let Some(fp) = &tc.file_path {
            candidates.push(fp.clone());
        }
        if !tc.input_json.trim().is_empty()
            && let Ok(parsed) = serde_json::from_str::<Value>(&tc.input_json)
        {
            for key in ["path", "file_path", "file", "dir", "directory", "folder", "root", "cwd"] {
                if let Some(v) = parsed
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    candidates.push(v.to_string());
                }
            }
        }
        if candidates.is_empty() {
            // Try trailing path token in tool titles like "Read Cargo.toml" or "List crates/term_app"
            for tok in tc.title.split_whitespace().rev() {
                if tok.contains('/') || tok.contains('.') {
                    candidates.push(tok.to_string());
                    break;
                }
            }
        }
        for raw in candidates {
            let resolved = self.resolve_path(&raw);
            if resolved.is_file() {
                return Some((resolved, false));
            }
            if resolved.is_dir() {
                return Some((resolved, true));
            }
        }
        None
    }
}

impl Render for AgentPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Pull any freshly-arrived ACP streaming deltas directly on the 120Hz frame boundary.
        let _ = self.sync_session_snapshot(cx);

        let theme_state = cx.global::<AppThemeState>();
        let tokens = theme_state.tokens.clone();
        let backdrop_style = theme_state.settings.agent_backdrop_style;
        let is_hero = !self.has_conversation() && self.inspecting_worker_id.is_none();
        let is_streaming = self.snapshot.status.is_busy();
        let has_running_workers = self.snapshot.active_subagent_count() > 0;
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_anim_frame)
            .as_secs_f32()
            .min(0.05);
        self.last_anim_frame = now;

        let stream_catching_up = self.advance_smooth_stream(dt, cx.reduce_motion());

        // Native 120Hz ProMotion frame-clock for smooth streaming output reveal, top shimmer,
        // working ring, animated pixelated start-page backdrop, and effort slider sheen.
        let needs_clock = is_streaming
            || stream_catching_up
            || has_running_workers
            || self.layerfs_busy
            || is_hero
            || self.overlay == ActiveOverlay::ModelAndProvider;
        if needs_clock && !cx.reduce_motion() {
            let speed = if is_streaming || has_running_workers || self.layerfs_busy {
                1.4
            } else {
                0.75
            };
            self.anim_phase =
                (self.anim_phase + dt * speed) % (std::f32::consts::TAU * 16.0);
            window.request_animation_frame();
        }

        let inspected_worker = self.inspecting_worker_id.as_deref().and_then(|wid| {
            self.snapshot
                .subagents
                .iter()
                .find(|w| w.id == wid)
                .cloned()
        });

        let pane_key = self.pane_id.0.as_u128() as u64;
        let stage_id = if is_hero {
            "hero".to_string()
        } else if let Some(w) = inspected_worker.as_ref() {
            format!("worker-{}", w.id)
        } else {
            "main".to_string()
        };
        let stage_t = sample_enter(
            SharedString::from(format!("agent-stage-{pane_key}-{stage_id}")),
            175,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let model_pres = sample_presence(
            ("agent-ov-model", pane_key),
            self.overlay == ActiveOverlay::ModelAndProvider,
            popover_transition(),
            window,
            cx,
        );
        let ctx_pres = sample_presence(
            ("agent-ov-ctx", pane_key),
            self.overlay == ActiveOverlay::ContextBreakdown,
            popover_transition(),
            window,
            cx,
        );
        let todo_pres = sample_presence(
            ("agent-ov-todo", pane_key),
            self.overlay == ActiveOverlay::TodoPane && !self.snapshot.plan.is_empty(),
            popover_transition(),
            window,
            cx,
        );
        let mcp_pres = sample_presence(
            ("agent-ov-mcp", pane_key),
            self.overlay == ActiveOverlay::McpDrawer,
            popover_transition(),
            window,
            cx,
        );
        let ws_pres = sample_presence(
            ("agent-ov-ws", pane_key),
            self.overlay == ActiveOverlay::WorkspacePopover,
            popover_transition(),
            window,
            cx,
        );

        let stage_el = if is_hero {
            self.render_hero_stage(&tokens, window, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(if let Some(worker) = inspected_worker.as_ref() {
                    self.render_worker_inspector(worker, &tokens, cx)
                } else {
                    self.render_transcript(&tokens, window, cx)
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(22.0))
                        .pb(px(14.0))
                        .pt(px(4.0))
                        .child(
                            div()
                                .w_full()
                                .when_some(
                                    cx.global::<AppThemeState>()
                                        .settings
                                        .agent_transcript_width
                                        .max_width_px(),
                                    |d, mw| d.max_w(px(mw)),
                                )
                                .mx_auto()
                                .child(self.render_composer_dock(&tokens, false, window, cx)),
                        ),
                )
                .into_any_element()
        };

        let model_overlay = model_pres.should_render().then(|| {
            let model_opt = self.snapshot.config_option("model");
            let thinking_opt = self
                .snapshot
                .config_option("thought_level")
                .or_else(|| self.snapshot.config_option("thinking"));
            let model_raw_id = model_opt
                .map(|o| o.current_value.clone())
                .unwrap_or_else(|| "google-ai-ultra/gemini-4-neon".to_string());
            let model_label = model_opt
                .map(|o| shorten_model_label(o.current_label()))
                .unwrap_or_else(|| "Gemini 4 Neon".to_string());
            let (_, prov_name, _, _) = infer_provider_meta(&model_raw_id);
            self.render_model_and_provider_popover(
                model_opt,
                thinking_opt,
                &model_raw_id,
                &model_label,
                prov_name,
                is_hero,
                &tokens,
                model_pres.progress.clamp(0.0, 1.0),
                window,
                cx,
            )
        });
        let ctx_overlay = ctx_pres.should_render().then(|| {
            self.render_context_breakdown_popover(
                &tokens,
                ctx_pres.progress.clamp(0.0, 1.0),
                cx,
            )
        });
        let todo_overlay = (todo_pres.should_render() && !self.snapshot.plan.is_empty()).then(|| {
            self.render_todo_pane_popover(
                &tokens,
                todo_pres.progress.clamp(0.0, 1.0),
                window,
                cx,
            )
        });
        let mcp_overlay = mcp_pres.should_render().then(|| {
            self.render_mcp_drawer(&tokens, mcp_pres.progress.clamp(0.0, 1.0), window, cx)
        });
        let ws_overlay = ws_pres.should_render().then(|| {
            self.render_workspace_popover(&tokens, ws_pres.progress.clamp(0.0, 1.0), cx)
        });

        div()
            .id(("agent-pane-root", self.pane_id.0.as_u128() as usize))
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.emit(AgentPaneEvent::Focused(this.pane_id));
                    if !this.composer.read(cx).focus_handle(cx).is_focused(window) {
                        this.focus_handle.focus(window, cx);
                    }
                    if this.overlay != ActiveOverlay::None {
                        this.overlay = ActiveOverlay::None;
                        this.thinking_drag_ratio = None;
                        cx.notify();
                    }
                }),
            )
            // Theme-matched translucent glass + animated pixelated atmospheric backdrop
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(render_ambient_agent_backdrop(
                        self.anim_phase,
                        is_streaming,
                        &tokens,
                        backdrop_style,
                        is_hero,
                    )),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_header(&tokens, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .opacity(stage_t)
                            .pt(px((1.0 - stage_t) * 4.0))
                            .child(stage_el),
                    ),
            )
            .when_some(model_overlay, |el, ov| el.child(ov))
            .when_some(ctx_overlay, |el, ov| el.child(ov))
            .when_some(todo_overlay, |el, ov| el.child(ov))
            .when_some(mcp_overlay, |el, ov| el.child(ov))
            .when_some(ws_overlay, |el, ov| el.child(ov))
    }
}

// ── Helpers & Pure Rendering Components ──────────────────────────────────────

fn collect_effective_mcp_servers(cwd: &PathBuf, cx: &App) -> (Option<String>, Vec<McpServerEntry>) {
    let s = &cx.global::<AppThemeState>().settings;
    let mut servers = discover_mcp_servers(
        Some(cwd.as_path()),
        &s.agent_custom_mcp_servers,
        &s.agent_disabled_mcp_servers,
    );
    let iso_servers = build_isolation_mcp_servers(
        s.agent_attach_layerfs_mcp,
        s.agent_layerfs_mcp_admin,
        s.agent_attach_sandbox_mgmt_mcp,
        s.agent_attach_sandbox_runtime_mcp,
        s.agent_attach_sandbox_obs_mcp,
    );
    let disabled: HashSet<String> = s
        .agent_disabled_mcp_servers
        .iter()
        .map(|d| d.trim().to_ascii_lowercase())
        .collect();
    let existing: HashSet<String> = servers
        .iter()
        .map(|e| e.name.to_ascii_lowercase())
        .collect();
    for mut entry in iso_servers {
        let key = entry.name.to_ascii_lowercase();
        if !existing.contains(&key) {
            if disabled.contains(&key) {
                entry.enabled = false;
            }
            servers.push(entry);
        }
    }
    (s.agent_omp_binary.clone(), servers)
}

fn render_infra_status_row(
    name: &'static str,
    installed: bool,
    detail: &'static str,
    install_cmd: Option<&'static str>,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(if installed {
                    rgb_hex(0x5EB878)
                } else {
                    rgb_hex(0xF59E0B)
                }))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .child(detail),
                ),
        )
        .when_some(install_cmd, |el, cmd| {
            el.child(
                Button::new(SharedString::from(format!("install-{name}")))
                    .label("Install")
                    .xsmall()
                    .outline()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overlay = ActiveOverlay::None;
                        cx.emit(AgentPaneEvent::RunInTerminal {
                            command: cmd.to_string(),
                        });
                    })),
            )
        })
        .into_any_element()
}

fn render_inline_diff_body(
    diff: &AgentInlineDiff,
    style: AgentDiffViewStyle,
    expanded: bool,
    tokens: &ThemeTokens,
) -> AnyElement {
    let old_lines: Vec<&str> = diff.old_text.lines().collect();
    let new_lines: Vec<&str> = diff.new_text.lines().collect();
    let cap = if expanded { 80 } else { 14 };

    let del_bg = rgb_hex(0xF27983).opacity(0.11);
    let del_word_bg = rgb_hex(0xF27983).opacity(0.28);
    let add_bg = rgb_hex(0x5EB878).opacity(0.11);
    let add_word_bg = rgb_hex(0x5EB878).opacity(0.28);

    if style == AgentDiffViewStyle::Split {
        let rows = old_lines.len().max(new_lines.len()).min(cap);
        return div()
            .p(px(8.0))
            .font_family("Menlo")
            .text_size(px(11.0))
            .line_height(px(16.5))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children((0..rows).map(|i| {
                let l = old_lines.get(i).copied().unwrap_or("");
                let r = new_lines.get(i).copied().unwrap_or("");
                let same = l == r;
                let (l_spans, r_spans) = if same {
                    (Vec::new(), Vec::new())
                } else {
                    compute_word_diff(l, r)
                };
                div()
                    .w_full()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .bg(if same || l.is_empty() {
                                Hsla::transparent_black()
                            } else {
                                del_bg
                            })
                            .text_color(if same {
                                tokens.text_muted
                            } else {
                                rgb_hex(0xF27983)
                            })
                            .child(if same {
                                div().truncate().child(l.to_string())
                            } else {
                                render_word_spans(&l_spans, del_word_bg)
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .bg(if same || r.is_empty() {
                                Hsla::transparent_black()
                            } else {
                                add_bg
                            })
                            .text_color(if same {
                                tokens.text_muted
                            } else {
                                rgb_hex(0x5EB878)
                            })
                            .child(if same {
                                div().truncate().child(r.to_string())
                            } else {
                                render_word_spans(&r_spans, add_word_bg)
                            }),
                    )
            }))
            .into_any_element();
    }

    let mut rows: Vec<AnyElement> = Vec::new();
    let max_old = old_lines.len().min(cap);
    let max_new = new_lines.len().min(cap);
    let paired = old_lines.len() == new_lines.len();
    for (i, line) in old_lines.iter().take(max_old).enumerate() {
        let spans = if paired {
            Some(compute_word_diff(line, new_lines[i]).0)
        } else {
            None
        };
        rows.push(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(1.0))
                .bg(del_bg)
                .flex()
                .gap(px(6.0))
                .text_color(rgb_hex(0xF27983))
                .child("−")
                .child(if let Some(sp) = spans {
                    render_word_spans(&sp, del_word_bg)
                } else {
                    div().child((*line).to_string())
                })
                .into_any_element(),
        );
    }
    for (i, line) in new_lines.iter().take(max_new).enumerate() {
        let spans = if paired {
            Some(compute_word_diff(old_lines[i], line).1)
        } else {
            None
        };
        rows.push(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(1.0))
                .bg(add_bg)
                .flex()
                .gap(px(6.0))
                .text_color(rgb_hex(0x5EB878))
                .child("+")
                .child(if let Some(sp) = spans {
                    render_word_spans(&sp, add_word_bg)
                } else {
                    div().child((*line).to_string())
                })
                .into_any_element(),
        );
    }

    div()
        .py(px(6.0))
        .font_family("Menlo")
        .text_size(px(11.0))
        .line_height(px(16.5))
        .flex()
        .flex_col()
        .children(rows)
        .into_any_element()
}

fn render_word_spans(spans: &[term_core::WordDiffSpan], highlight_bg: Hsla) -> gpui_kit::Div {
    div()
        .flex()
        .flex_wrap()
        .children(spans.iter().map(|s| {
            div()
                .when(s.changed, |el| el.px(px(2.0)).rounded(px(3.0)).bg(highlight_bg))
                .child(s.text.clone())
        }))
}

fn transcript_content_fingerprint(snap: &AgentTranscriptState) -> (usize, usize) {
    let mut bytes = 0usize;
    for item in &snap.items {
        match item {
            AgentTranscriptItem::User { text, .. } => bytes += text.len(),
            AgentTranscriptItem::Thinking { text, .. } => bytes += text.len(),
            AgentTranscriptItem::Assistant { text, .. } => bytes += text.len(),
            AgentTranscriptItem::Tool(tc) => {
                bytes += tc.output_text.len() + tc.terminal_output.len() + tc.input_json.len();
            }
            AgentTranscriptItem::Permission(p) => bytes += p.summary.len(),
            AgentTranscriptItem::Elicitation(e) => bytes += e.message.len(),
            AgentTranscriptItem::Notice { text, .. } => bytes += text.len(),
        }
    }
    (snap.items.len(), bytes)
}

fn is_foldable_work_item(item: &AgentTranscriptItem) -> bool {
    matches!(
        item,
        AgentTranscriptItem::Thinking { .. } | AgentTranscriptItem::Tool(_)
    )
}

fn pretty_json_clip(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let formatted = serde_json::from_str::<Value>(trimmed)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| trimmed.to_string());
    if formatted.chars().count() > max_chars {
        let clipped: String = formatted.chars().take(max_chars).collect();
        format!("{clipped}\n…")
    } else {
        formatted
    }
}

pub fn infer_provider_meta(model_id: &str) -> (String, &'static str, &'static str, Hsla) {
    let lower = model_id.to_ascii_lowercase();
    let prefix = lower.split('/').next().unwrap_or("");
    if prefix.contains("google") || prefix.contains("gemini") || lower.contains("gemini") {
        ("google".to_string(), "Google", "G", rgb_hex(0x38BDF8))
    } else if prefix.contains("anthropic") || lower.contains("claude") {
        ("anthropic".to_string(), "Anthropic", "A", rgb_hex(0xE89B6C))
    } else if prefix.contains("openai")
        || prefix.contains("codex")
        || lower.contains("gpt-")
        || lower.contains("/o1")
        || lower.contains("/o3")
        || lower.contains("/o4")
    {
        ("openai".to_string(), "OpenAI", "O", rgb_hex(0x34D399))
    } else if prefix.contains("deepseek") || lower.contains("deepseek") {
        ("deepseek".to_string(), "DeepSeek", "D", rgb_hex(0x818CF8))
    } else if prefix.contains("xai") || lower.contains("grok") {
        ("xai".to_string(), "xAI", "X", rgb_hex(0xCBD5E1))
    } else if prefix.contains("fireworks") {
        ("fireworks".to_string(), "Fireworks", "F", rgb_hex(0xFB923C))
    } else if prefix.contains("ollama") || prefix.contains("local") || prefix.contains("mlx") {
        ("local".to_string(), "Local", "L", rgb_hex(0xA78BFA))
    } else if prefix.contains("openrouter") {
        ("openrouter".to_string(), "OpenRouter", "R", rgb_hex(0xF472B6))
    } else if prefix.contains("meta") || lower.contains("llama") || lower.contains("muse") {
        ("meta".to_string(), "Meta", "M", rgb_hex(0x60A5FA))
    } else if prefix.contains("kimi") || prefix.contains("moonshot") {
        ("kimi".to_string(), "Kimi", "K", rgb_hex(0x22D3EE))
    } else if !prefix.is_empty() && lower.contains('/') {
        (prefix.to_string(), "Provider", "P", rgb_hex(0x8AC5BD))
    } else {
        ("omp".to_string(), "OMP", "M", rgb_hex(0x8AC5BD))
    }
}

fn infer_model_badges(value: &str, name: &str) -> Vec<&'static str> {
    let hay = format!("{value} {name}").to_ascii_lowercase();
    let mut badges = Vec::new();
    if hay.contains("opus")
        || hay.contains("neon")
        || hay.contains("hydrogen")
        || hay.contains("-pro")
        || hay.contains(" pro")
    {
        badges.push("Frontier");
    } else if hay.contains("flash")
        || hay.contains("haiku")
        || hay.contains("helium")
        || hay.contains("-mini")
        || hay.contains(" mini")
        || hay.contains("-fast")
        || hay.contains("smol")
    {
        badges.push("Fast");
    }
    badges
}

fn subagent_role_icon(role: &str) -> IconName {
    match role.to_ascii_lowercase().as_str() {
        "scout" | "explore" | "research" => IconName::Telescope,
        "reviewer" | "code-reviewer" => IconName::Eye,
        "security-reviewer" | "security" => IconName::Shield,
        "sonic" | "fast" => IconName::Zap,
        _ => IconName::Cpu,
    }
}

fn matching_slash_commands(input: &str, live: &[AgentSlashCommand]) -> Vec<AgentSlashCommand> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('/') || trimmed.contains(' ') || trimmed.contains('\n') {
        return Vec::new();
    }
    let query = trimmed[1..].to_ascii_lowercase();
    let defaults = [
        ("compact", "Compact conversation context window"),
        ("plan", "Toggle Plan Mode"),
        ("clear", "Start a fresh conversation"),
        ("model", "Switch active model"),
    ];
    let mut pool: Vec<AgentSlashCommand> = if !live.is_empty() {
        live.to_vec()
    } else {
        defaults
            .iter()
            .map(|(n, d)| AgentSlashCommand {
                name: (*n).to_string(),
                description: (*d).to_string(),
                hint: None,
            })
            .collect()
    };
    pool.retain(|c| query.is_empty() || c.name.to_ascii_lowercase().starts_with(&query));
    pool
}

fn tool_category_visual(cat: AgentToolCategory) -> (IconName, Hsla) {
    match cat {
        AgentToolCategory::Read => (IconName::FileText, rgb_hex(0x8AC5BD)),
        AgentToolCategory::Edit => (IconName::FilePen, rgb_hex(0xE8B968)),
        AgentToolCategory::Shell => (IconName::SquareTerminal, rgb_hex(0x8AC5BD)),
        AgentToolCategory::Search => (IconName::FileSearch, rgb_hex(0x93C5FD)),
        AgentToolCategory::Web => (IconName::Globe, rgb_hex(0x7DD3FC)),
        AgentToolCategory::Lsp => (IconName::SquareCode, rgb_hex(0xC4B5FD)),
        AgentToolCategory::Debug => (IconName::Bug, rgb_hex(0xFBBF24)),
        AgentToolCategory::Todo => (IconName::ListTodo, rgb_hex(0x6EE7B7)),
        AgentToolCategory::Ask => (IconName::MessageCircle, rgb_hex(0xE8B968)),
        AgentToolCategory::GitHub => (IconName::GitPullRequest, rgb_hex(0xA5B4FC)),
        AgentToolCategory::Checkpoint => (IconName::Flag, rgb_hex(0x9AD2CA)),
        AgentToolCategory::Memory => (IconName::Database, rgb_hex(0xDDD6FE)),
        AgentToolCategory::Security => (IconName::Shield, rgb_hex(0xFCA5A5)),
        AgentToolCategory::Browser => (IconName::Compass, rgb_hex(0x67E8F9)),
        AgentToolCategory::Mcp => (IconName::Blocks, rgb_hex(0x6BB5AC)),
        AgentToolCategory::Subagent => (IconName::Workflow, rgb_hex(0x8AC5BD)),
        AgentToolCategory::Other => (IconName::Wrench, rgb_hex(0xADA69F)),
    }
}

fn tool_status_color(status: AgentToolStatus) -> Hsla {
    match status {
        AgentToolStatus::Running => rgb_hex(0xE8B968),
        AgentToolStatus::Completed => rgb_hex(0x5EB878),
        AgentToolStatus::Failed => rgb_hex(0xF27983),
    }
}

fn subagent_role_colors(role: &str, status: AgentToolStatus) -> (Hsla, Hsla) {
    let dot = tool_status_color(status);
    let bg = match role.to_ascii_lowercase().as_str() {
        "scout" => rgb_hex(0x60A5FA).opacity(0.20),
        "reviewer" | "security-reviewer" => rgb_hex(0xF59E0B).opacity(0.22),
        "sonic" => rgb_hex(0xA78BFA).opacity(0.22),
        _ => rgb_hex(0x4C847E).opacity(0.26),
    };
    (dot, bg)
}

fn context_ring_color(ratio: f32) -> Hsla {
    if ratio >= 0.88 {
        rgb_hex(0xF27983)
    } else if ratio >= 0.68 {
        rgb_hex(0xF59E0B)
    } else {
        rgb_hex(0x8AC5BD)
    }
}

fn shorten_model_label(raw: &str) -> String {
    let clean = raw.rsplit('/').next().unwrap_or(raw);
    if clean.len() > 22 {
        format!("{}…", &clean[..21])
    } else {
        clean.to_string()
    }
}

fn extract_command_preview(input_json: &str, fallback: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(input_json)
        && let Some(cmd) = val
            .get("command")
            .or_else(|| val.get("cmd"))
            .or_else(|| val.get("code"))
            .and_then(Value::as_str)
    {
        return cmd.trim().to_string();
    }
    fallback.to_string()
}

fn split_thinking_heading(text: &str) -> (Option<String>, String) {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return (None, String::new());
    };
    let rest: String = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    let f = first.trim();
    if let Some(inner) = f.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
        let trimmed = inner.trim();
        if !trimmed.is_empty() && trimmed.len() <= 72 {
            return (Some(trimmed.to_string()), rest);
        }
    }
    if !rest.is_empty() && !f.is_empty() && f.len() <= 64 && !f.ends_with('.') {
        return (Some(f.trim_start_matches('#').trim().to_string()), rest);
    }
    (None, text.to_string())
}

fn strip_markdown_emphasis(input: &str) -> String {
    input
        .lines()
        .map(|l| l.trim_start_matches('#').trim_start().replace("**", ""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_ansi_basic(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for nc in chars.by_ref() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        let secs = ms / 1_000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn is_safe_project_dir_for_auto_layerfs(dir: &PathBuf) -> bool {
    if !dir.is_dir() || dir.as_path() == std::path::Path::new("/") {
        return false;
    }
    if let Some(home) = dirs::home_dir() {
        if dir == &home || dir.starts_with(home.join(".layerfs")) {
            return false;
        }
    }
    true
}

fn format_context_percent(u: &term_core::AgentUsageMetrics) -> String {
    let p = u.context_percent_precise();
    if p > 0.0 && p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{}%", u.context_percent())
    }
}

fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Strips quotes, backticks, `file://` prefix, and trailing `:line` / `:start-end` / `#L10`
/// line-range suffixes so agent tool paths resolve reliably to files and folders on disk.
fn strip_path_line_suffix(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')'));
    if let Some(rest) = s.strip_prefix("file://") {
        s = rest;
    }
    if let Some((base, _)) = s.split_once("#L") {
        s = base;
    }
    // Strip trailing `:123` or `:10-45` or `:10:4`
    if let Some(idx) = s.rfind(':') {
        let suffix = &s[idx + 1..];
        if !suffix.is_empty()
            && suffix
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | ','))
        {
            let before = &s[..idx];
            if !before.is_empty() {
                s = before;
            }
        }
    }
    s.to_string()
}

fn resolve_agent_path(cwd: &PathBuf, raw: &str) -> PathBuf {
    let cleaned = strip_path_line_suffix(raw);
    if let Some(rest) = cleaned.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if cleaned == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    let p = PathBuf::from(&cleaned);
    if p.is_absolute() {
        p
    } else {
        cwd.join(p)
    }
}

/// Returns a smooth, UTF-8-safe prefix of `text` up to `target_bytes`, snapping gently at nearby
/// whitespace so words flow smoothly without flickering raw incomplete markdown link URLs.
fn smooth_stream_prefix(text: &str, target_bytes: usize) -> &str {
    if target_bytes >= text.len() {
        return text;
    }
    let mut end = text.floor_char_boundary(target_bytes);
    if end == 0 {
        return "";
    }
    let bytes = text.as_bytes();
    // If cutting inside an ASCII alphanumeric word, back up slightly to the nearest word boundary
    // (within 14 bytes) so words glide in intact while long code tokens still stream smoothly.
    if end < bytes.len()
        && bytes[end - 1].is_ascii_alphanumeric()
        && bytes[end].is_ascii_alphanumeric()
    {
        let floor_bound = end.saturating_sub(14);
        let mut scan = end;
        while scan > floor_bound {
            if !bytes[scan - 1].is_ascii_alphanumeric() {
                end = scan;
                break;
            }
            scan -= 1;
        }
    }
    // Avoid exposing an unclosed markdown link destination like `[shell.rs](file:///...`
    if let Some(open_link) = text[..end].rfind("](") {
        let after = &text[open_link + 2..end];
        if !after.contains(')')
            && !after.contains('\n')
            && let Some(bracket) = text[..open_link].rfind('[')
        {
            end = bracket;
        }
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_path_line_suffix_cleans_lines_ranges_and_uris() {
        assert_eq!(
            strip_path_line_suffix("crates/term_app/src/shell.rs:10-45"),
            "crates/term_app/src/shell.rs"
        );
        assert_eq!(
            strip_path_line_suffix("file:///Users/demo/src/main.rs#L42"),
            "/Users/demo/src/main.rs"
        );
        assert_eq!(strip_path_line_suffix("`crates/term_app`"), "crates/term_app");
    }

    #[test]
    fn smooth_stream_prefix_respects_utf8_words_and_markdown_links() {
        let sample = "Hello world from [shell.rs](file:///tmp/shell.rs) — smooth!";
        assert_eq!(smooth_stream_prefix(sample, 8), "Hello ");
        assert_eq!(smooth_stream_prefix(sample, 32), "Hello world from ");
        assert_eq!(smooth_stream_prefix(sample, sample.len()), sample);
    }
}
