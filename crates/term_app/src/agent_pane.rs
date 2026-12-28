use crate::actions::{
    AgentComposerBackTab, AgentComposerDown, AgentComposerTab, AgentComposerUp, ToggleFind,
};
use crate::agent_canvas::{
    effort_index_for_ratio, effort_slider_ratio_from_x, render_ambient_agent_backdrop,
    render_animated_theme_gradient_line, render_dot_matrix_wordmark, render_progress_ring,
    render_sailry_effort_track, render_streaming_shimmer_bar, render_task_card_progress_bar,
    render_working_ring, thinking_effort_colors,
};
use crate::agent_rich_blocks::{
    RichBlockUiState, render_rich_markdown_body, render_smart_markdown_view,
    render_tool_script_card,
};
use crate::motion::{
    nav_spring, popover_transition, progress_spring, sample_enter, sample_presence, slider_spring,
    smooth_reveal, spring_f32,
};
use crate::provider_assets::render_provider_svg;
use crate::theme::{
    AppThemeState, ThemeTokens, bubble_composer_shadows, floating_shadows, mix_hsla,
    popover_shadows, px, rgb_hex, top_dock_shadows,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::{FollowMode, ListAlignment, ListOffset, ListState, list};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle,
    DragMoveEvent, EmptyView, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    FontWeight, Hsla, Image as GpuiImage, ImageFormat, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit, ParentElement, PathPromptOptions, Pixels,
    Render, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, StyledImage as _, Subscription, Task, Window, canvas, div, img, point, relative,
};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use term_core::{
    AgentChatStyle, AgentCheckpointHandle, AgentComposerLayout, AgentComposerShape,
    AgentConfigOption, AgentDiffViewStyle,
    AgentElicitationField, AgentElicitationFieldKind, AgentElicitationPrompt, AgentHeroStyle,
    AgentImageAttachment, AgentInlineDiff, AgentInterfaceMode, AgentIrcDirection,
    AgentIsolationMode, AgentKind, AgentPendingAlert, AgentPermissionMode, AgentPermissionPrompt,
    AgentPlanReviewMeta, AgentRunStatus, AgentSandboxMode, AgentSandboxPolicy, AgentSession,
    AgentSlashCommand, AgentSubagentWorker, AgentToolCall, AgentToolCategory, AgentToolDisplay,
    AgentToolStatus, AgentTranscriptItem, AgentTranscriptState, AgentUserBubbleStyle,
    ContextSliceRole, CustomMcpServer, EPHEMERAL_SANDBOX_INSTALL_CMD, GitDiffScope, InstalledSkill,
    IsolationInfraStatus, LAYERFS_INSTALL_CMD, LayerFsWorkspaceInfo, McpServerEntry,
    OmpSessionSummary, PaneId, SessionCheckpointStore, build_builtin_browser_mcp_server,
    build_builtin_memory_mcp_server, build_builtin_workspace_mcp_server,
    build_isolation_mcp_servers, collect_git_modified_paths, compute_context_breakdown,
    compute_word_diff, default_notify_socket_path, default_plan_save_path, detect_git_context,
    detect_isolation_infra, discover_mcp_servers_with_enabled, ensure_ephemeral_sandbox_gateway,
    ensure_layerfs_home_ready, format_relative_time, git_list_commits, git_repo_root,
    git_unified_patch, image_attachment_from_bytes, is_os_sandbox_supported, isolation_env_vars,
    layerfs_mount_isolated_workspace, layerfs_publish_and_export, layerfs_workspace_cleanup,
    layerfs_workspace_commit, layerfs_workspace_status, list_omp_sessions,
    load_image_attachment_from_path, load_omp_live_config, now_unix_ms,
    parse_skill_invocation_message, resolve_agent_binary, resolve_plan_disk_path,
    sanitize_user_message_for_display, save_plan_markdown, scan_installed_omp_skills,
};

#[derive(Clone)]
struct ComposerAttachment {
    data: AgentImageAttachment,
    preview: Arc<GpuiImage>,
}

impl ComposerAttachment {
    fn from_core(data: AgentImageAttachment) -> Self {
        let fmt = ImageFormat::from_mime_type(&data.mime_type).unwrap_or(ImageFormat::Png);
        let preview = Arc::new(GpuiImage::from_bytes(fmt, data.bytes.clone()));
        Self { data, preview }
    }
}

/// Coarse live activity state of an `AgentPaneView`, surfaced in the sidebar,
/// tab strip, and split pane headers so background work is visible at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentPaneActivity {
    #[default]
    Idle,
    Working,
    Done,
    NeedsInput,
}

#[derive(Debug, Clone)]
pub enum AgentPaneEvent {
    Focused(PaneId),
    ContextMenu {
        pane_id: PaneId,
        position: gpui_kit::Point<gpui_kit::Pixels>,
    },
    OpenHistoryInSplit {
        agent: AgentKind,
        cwd: PathBuf,
        session_id: String,
    },
    ReturnToTerminal {
        pane_id: PaneId,
    },
    SwitchToCli {
        pane_id: PaneId,
        agent: AgentKind,
        session_id: Option<String>,
    },
    AgentChanged {
        pane_id: PaneId,
        agent: AgentKind,
    },
    SetAgentInterface(AgentInterfaceMode),
    SessionIdChanged {
        pane_id: PaneId,
        session_id: Option<String>,
    },
    TitleChanged {
        pane_id: PaneId,
        title: Option<String>,
    },
    ActivityChanged,
    OpenFile {
        path: PathBuf,
    },
    OpenAgentSettings,
    RunInTerminal {
        command: String,
    },
    Alert {
        pane_id: PaneId,
        agent: AgentKind,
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
    UpdateSandboxPolicy {
        permission_mode: AgentPermissionMode,
        sandbox_mode: AgentSandboxMode,
        network_access: bool,
    },
    OpenBrowser {
        url: Option<String>,
        pip: bool,
    },
    OpenSecretsVault,
    OpenMemory,
    SpawnBtwThread {
        agent: AgentKind,
        cwd: PathBuf,
        title: String,
        forked_context: String,
        forked_turns: usize,
        initial_prompt: Option<String>,
    },
    OpenDiffReview {
        repo_root: PathBuf,
        focus_path: Option<String>,
        agent_review: bool,
        agent_pane_id: PaneId,
    },
    SpawnHandoffThread {
        target_agent: AgentKind,
        cwd: PathBuf,
        title: String,
        draft_prompt: String,
    },
    CheckpointsChanged {
        pane_id: PaneId,
    },
}

#[derive(Clone, Copy)]
struct ThinkingSliderDrag;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveOverlay {
    None,
    AgentSwitcher,
    ModelAndProvider,
    ContextBreakdown,
    TodoPane,
    McpDrawer,
    WorkspacePopover,
    SandboxPopover,
    SessionHistory,
    HandoffPicker,
}

#[derive(Debug, Clone, Default)]
struct ElicitationFieldAnswer {
    selected: Vec<String>,
    other_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ComposerMention {
    File { rel_path: String },
    GitDiff { staged: bool },
    GitBranch,
    WorkspaceStatus,
}

impl ComposerMention {
    fn label(&self) -> String {
        match self {
            Self::File { rel_path } => {
                let short = rel_path.rsplit('/').next().unwrap_or(rel_path);
                format!("@{short}")
            }
            Self::GitDiff { staged: false } => "@diff".to_string(),
            Self::GitDiff { staged: true } => "@staged".to_string(),
            Self::GitBranch => "@branch".to_string(),
            Self::WorkspaceStatus => "@terminal".to_string(),
        }
    }

    fn key(&self) -> String {
        match self {
            Self::File { rel_path } => format!("file:{rel_path}"),
            Self::GitDiff { staged: false } => "diff".to_string(),
            Self::GitDiff { staged: true } => "staged".to_string(),
            Self::GitBranch => "branch".to_string(),
            Self::WorkspaceStatus => "terminal".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
struct QuotedExcerpt {
    id: String,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TranscriptRowSpec {
    FoldedWorkGroup {
        start_idx: usize,
        end_idx: usize,
        is_finished: bool,
        turn_idx: usize,
    },
    GroupedReads {
        start_idx: usize,
        end_idx: usize,
        turn_idx: usize,
    },
    Item {
        item_idx: usize,
        turn_idx: usize,
    },
    BottomPad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PlanCardMode {
    #[default]
    Preview,
    Edit,
    Revise,
    Save,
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum DockTaskRef {
    Worker(String),
    BgJob(String),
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
    pub agent_kind: AgentKind,
    focus_handle: FocusHandle,
    pub cwd: PathBuf,
    origin_cwd: PathBuf,
    git_branch: Option<String>,
    git_dirty_count: usize,
    session: Option<AgentSession>,
    start_error: Option<String>,
    snapshot: AgentTranscriptState,
    last_revision: u64,
    last_content_fingerprint: (usize, usize),
    transcript_list_state: ListState,
    render_rows: Vec<TranscriptRowSpec>,
    render_row_fingerprints: Vec<u64>,
    user_turn_row_indices: HashMap<usize, usize>,
    last_rows_session_id: Option<String>,
    cached_rows_revision: u64,
    cached_rows_settings_sig: (bool, bool, bool, bool, u8, u8, u16, u8),
    cached_rows_toggle_gen: u64,
    cached_rows_stream_gen: u64,
    cached_rows_rich_gen: u64,
    work_group_toggle_gen: u64,
    stream_reveal_gen: u64,
    rich_ui_gen: u64,
    active_rail_turn: Option<usize>,
    last_emitted_sid: Option<String>,
    last_emitted_title: Option<String>,
    composer: Entity<TextareaState>,
    composer_focused: bool,
    pending_attachments: Vec<ComposerAttachment>,
    attached_mentions: Vec<ComposerMention>,
    mention_selected_idx: usize,
    cached_workspace_files: Vec<String>,
    workspace_files_loaded_cwd: Option<PathBuf>,
    quoted_excerpts: Vec<QuotedExcerpt>,
    confirm_restore_turn: Option<usize>,
    transcript_search_open: bool,
    transcript_search_input: Entity<InputState>,
    transcript_search_matches: Vec<usize>,
    transcript_search_cursor: usize,
    attachment_notice: Option<(String, Instant)>,
    transcript_image_cache: HashMap<String, Arc<GpuiImage>>,
    lightbox_image: Option<(String, Arc<GpuiImage>)>,
    prompt_history: Vec<String>,
    history_cursor: Option<usize>,
    installed_skills: Vec<InstalledSkill>,
    slash_selected_idx: usize,
    slash_cycle_query: Option<String>,
    slash_programmatic_edit: bool,
    slash_popover_scroll: ScrollHandle,
    worker_scroll: ScrollHandle,
    workers_hscroll: ScrollHandle,
    overlay: ActiveOverlay,
    popover_anchors: PopoverAnchorBounds,
    local_thinking_override: Option<String>,
    thinking_slider_bounds: Rc<Cell<(f32, f32)>>,
    thinking_drag_ratio: Option<f32>,
    omp_compaction_cfg: (bool, u32, u32),
    model_search_input: Entity<InputState>,
    selected_provider_filter: Option<String>,
    history_search_input: Entity<InputState>,
    history_sessions: Vec<OmpSessionSummary>,
    history_loading: bool,
    history_this_workspace_only: bool,
    history_selected_idx: usize,
    history_scroll: ScrollHandle,
    mcp_add_open: bool,
    mcp_name_input: Entity<InputState>,
    mcp_target_input: Entity<InputState>,
    mcp_new_transport: NewMcpTransportKind,
    workers_dock_expanded: bool,
    workers_seen_count: usize,
    worker_prompt_expanded: bool,
    queue_expanded: bool,
    last_queued_msg: Option<(String, Instant)>,
    pending_forked_context: Option<(String, usize)>,
    inspecting_worker_id: Option<String>,
    inspecting_bg_job_id: Option<String>,
    expanded_read_groups: HashSet<String>,
    expanded_work_groups: HashSet<String>,
    collapsed_work_groups: HashSet<String>,
    copied_item: Option<(String, Instant)>,
    _copied_clear_task: Option<Task<()>>,
    diff_style_override: Option<AgentDiffViewStyle>,
    elicitation_answers: HashMap<String, HashMap<String, ElicitationFieldAnswer>>,
    elicitation_text_inputs: HashMap<(String, String), Entity<InputState>>,
    elicitation_input_subs: HashMap<(String, String), Subscription>,
    elicitation_validation_error: HashMap<String, String>,
    plan_active_id: Option<String>,
    plan_card_mode: PlanCardMode,
    plan_edit_input: Entity<TextareaState>,
    plan_revise_input: Entity<InputState>,
    plan_save_path_input: Entity<InputState>,
    plan_edit_dirty: bool,
    plan_edit_seeding: bool,
    plan_saved_notice: Option<(String, bool)>,
    plan_last_saved_path: Option<PathBuf>,
    permission_mode: AgentPermissionMode,
    sandbox_mode: AgentSandboxMode,
    sandbox_network_access: bool,
    pending_policy_restart: bool,
    isolation_infra: IsolationInfraStatus,
    layerfs_workspace: Option<LayerFsWorkspaceInfo>,
    layerfs_busy: bool,
    layerfs_feedback: Option<(String, bool)>,
    anim_phase: f32,
    last_anim_frame: Instant,
    stream_reveal_bytes: HashMap<String, f32>,
    stream_reveal_scan_idx: usize,
    has_catching_up_stream: bool,
    is_tab_visible: bool,
    has_unread_completion: bool,
    was_working_last_check: bool,
    last_emitted_activity: AgentPaneActivity,
    cached_user_turns: Vec<(usize, String)>,
    cached_user_positions: Vec<f32>,
    image_cache_scanned_len: usize,
    tool_preview_cache: std::cell::RefCell<HashMap<String, (usize, Option<(PathBuf, bool)>)>>,
    rich_ui: RichBlockUiState,
    session_wakeup_tx: smol::channel::Sender<()>,
    _anim_clock_task: Option<Task<()>>,
    _poll_task: Task<()>,
    _subs: Vec<Subscription>,
}

impl Drop for AgentPaneView {
    fn drop(&mut self) {
        if let Some(ws) = self.layerfs_workspace.take() {
            let _ = std::thread::Builder::new()
                .name("layerfs-drop-cleanup".into())
                .spawn(move || {
                    let _ = layerfs_workspace_cleanup(&ws.handle, Some(&ws.project));
                });
        }
    }
}

impl EventEmitter<AgentPaneEvent> for AgentPaneView {}

impl Focusable for AgentPaneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }
}

impl AgentPaneView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pane_id: PaneId,
        agent_kind: AgentKind,
        cwd: PathBuf,
        resume_session_id: Option<String>,
        continue_latest: bool,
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
            cx.new(|cx| InputState::new(window, cx).placeholder("Search models…"));
        let history_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions…"));
        let mcp_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Server name (e.g. github)"));
        let mcp_target_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("npx -y @modelcontextprotocol/server-filesystem .")
        });
        let plan_edit_input = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .placeholder("Edit plan markdown…")
                .soft_wrap(true);
            st.set_auto_grow(6, 14, cx);
            st
        });
        let plan_revise_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Describe changes before running…")
        });
        let plan_save_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(".omp/plans/PLAN.md")
        });
        let transcript_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Find in conversation…")
        });
        let rich_ui = RichBlockUiState::default();
        let transcript_list_state = ListState::new(0, ListAlignment::Top, px(600.)).measure_all();
        transcript_list_state.set_follow_mode(FollowMode::Tail);
        {
            let row_tvs = rich_ui.row_text_views_handle();
            transcript_list_state.set_item_measurement_readiness(move |row_idx, app| {
                let map = row_tvs.borrow();
                let Some(states) = map.get(&row_idx) else {
                    return true;
                };
                states.iter().all(|tv| !tv.read(app).is_parsing())
            });
        }
        {
            let weak_self = cx.weak_entity();
            let last_scrolled_up = Rc::new(Cell::new(false));
            transcript_list_state.set_scroll_handler(move |event, _, cx| {
                // `ListState` holds a mutable borrow while invoking `scroll_handler`, so
                // inspect only `ListScrollEvent` fields here (never re-borrow `ListState`).
                let now_scrolled_up = !event.is_following_tail
                    && (event.is_scrolled || event.visible_range.end < event.count);
                if last_scrolled_up.replace(now_scrolled_up) != now_scrolled_up {
                    let weak = weak_self.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    });
                }
            });
        }

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &transcript_search_input,
            window,
            |this, _, ev: &InputEvent, _window, cx| match ev {
                InputEvent::Change => {
                    this.recompute_transcript_search_matches(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.step_transcript_search(if *shift { -1 } else { 1 }, cx);
                }
                _ => {}
            },
        ));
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
                    if this.slash_programmatic_edit {
                        this.slash_programmatic_edit = false;
                    } else {
                        this.slash_selected_idx = 0;
                        this.slash_cycle_query = None;
                        this.mention_selected_idx = 0;
                        let val = this.composer.read(cx).value().to_string();
                        if extract_active_mention_query(&val).is_some() {
                            this.ensure_workspace_files_loaded(cx);
                        }
                    }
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
        subs.push(cx.subscribe(&history_search_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.history_selected_idx = 0;
                this.history_scroll.scroll_to_item(0);
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&plan_edit_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && !this.plan_edit_seeding {
                this.plan_edit_dirty = true;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(
            &plan_revise_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_active_plan_revise(window, cx);
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &plan_save_path_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_active_plan_save(window, cx);
                }
            },
        ));

        let git_ctx = detect_git_context(&cwd);
        let git_branch = git_ctx.as_ref().and_then(|g| g.branch.clone());
        let git_dirty_count = collect_git_modified_paths(&cwd).len();
        let (binary_override, mcp_servers) = collect_effective_mcp_servers(agent_kind, &cwd, cx);
        let omp_override_for_cfg = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        let isolation_infra = detect_isolation_infra();
        let (isolation_mode, layerfs_store, sandbox_policy) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.agent_isolation_mode,
                s.agent_layerfs_store.clone(),
                AgentSandboxPolicy::from_settings(s),
            )
        };
        let permission_mode = sandbox_policy.permission_mode;
        let sandbox_mode = sandbox_policy.sandbox_mode;
        let sandbox_network_access = sandbox_policy.network_access;

        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        env_extra.extend(isolation_env_vars());

        let (session, start_error, snapshot) = match AgentSession::start(
            agent_kind,
            cwd.clone(),
            resume_session_id,
            continue_latest,
            binary_override.as_deref(),
            mcp_servers.clone(),
            env_extra,
            sandbox_policy,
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
                let mut snap = AgentTranscriptState::new(agent_kind, cwd.clone(), mcp_servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                (None, Some(err.to_string()), snap)
            }
        };

        // Automatic background bootstrap for LayerFS, Ephemeral Sandbox & compaction thresholds
        let is_driver = std::env::var_os("GPUI_KIT_DRIVER").is_some();
        let auto_cwd = cwd.clone();
        let omp_override_bg = omp_override_for_cfg;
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
                        let (_, servers) =
                            collect_effective_mcp_servers(view.agent_kind, &mount_path, cx);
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

        let (session_wakeup_tx, session_wakeup_rx) = smol::channel::bounded::<()>(1);
        if let Some(sess) = &session {
            let tx = session_wakeup_tx.clone();
            sess.set_wakeup(Arc::new(move || {
                let _ = tx.try_send(());
            }));
        }

        let last_revision = snapshot.revision;
        let last_content_fingerprint = transcript_content_fingerprint(&snapshot);
        let (cached_user_turns, cached_user_positions) = compute_user_turns_index(&snapshot.items);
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
        let initial_stream_scan_idx = snapshot.items.len();

        // Event-driven wakeup task: sleeps with 0% CPU when idle, coalesces rapid streaming
        // updates to ~30Hz while visible (or 4Hz on hidden background tabs), and only polls
        // subagent JSONL logs while subagents are actually running.
        let poll_task = cx.spawn(async move |this, cx| {
            let mut subagent_tick: u32 = 0;
            loop {
                let (has_running_subagents, is_visible) = this
                    .read_with(cx, |view, _| {
                        let sub = view
                            .snapshot
                            .subagents
                            .iter()
                            .any(|w| w.status == AgentToolStatus::Running || w.tool_count == 0);
                        (sub, view.is_tab_visible)
                    })
                    .unwrap_or((false, false));

                if has_running_subagents {
                    // Wait for either an instant session wakeup or a subagent tail tick.
                    let delay = Duration::from_millis(if is_visible { 450 } else { 900 });
                    let woke = smol::future::or(
                        async {
                            match session_wakeup_rx.recv().await {
                                Ok(()) => Some(true),
                                Err(_) => None,
                            }
                        },
                        async {
                            cx.background_executor().timer(delay).await;
                            Some(false)
                        },
                    )
                    .await;
                    match woke {
                        None => break,
                        Some(true) => {}
                        Some(false) => {
                            subagent_tick = subagent_tick.wrapping_add(1);
                        }
                    }
                } else if session_wakeup_rx.recv().await.is_err() {
                    break;
                }

                // Coalesce bursty streaming deltas so we never flood GPUI with per-token repaints.
                let coalesce_ms = if is_visible { 33 } else { 250 };
                cx.background_executor()
                    .timer(Duration::from_millis(coalesce_ms))
                    .await;
                while session_wakeup_rx.try_recv().is_ok() {}

                let should_tail_subagents = has_running_subagents && subagent_tick.is_multiple_of(2);
                let keep_going = this
                    .update(cx, |view, cx| {
                        if should_tail_subagents
                            && view
                                .snapshot
                                .subagents
                                .iter()
                                .any(|w| w.status == AgentToolStatus::Running || w.tool_count == 0)
                            && let Some(sess) = &view.session
                        {
                            sess.refresh_live_subagents();
                        }
                        view.poll_session(cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        });

        let bg_sessions = cx
            .background_executor()
            .spawn(async move { list_omp_sessions(None, false, 120) });
        cx.spawn(async move |this, cx| {
            let loaded = bg_sessions.await;
            let _ = this.update(cx, |view, cx| {
                view.history_sessions = loaded;
                view.history_loading = false;
                cx.notify();
            });
        })
        .detach();
        let skills_cwd = cwd.clone();
        let bg_skills = cx
            .background_executor()
            .spawn(async move { scan_installed_omp_skills(Some(&skills_cwd)) });
        cx.spawn(async move |this, cx| {
            let loaded = bg_skills.await;
            let _ = this.update(cx, |view, cx| {
                view.installed_skills = loaded;
                cx.notify();
            });
        })
        .detach();
        let focus_handle = cx.focus_handle();
        let origin_cwd = cwd.clone();
        Self {
            pane_id,
            agent_kind,
            focus_handle,
            cwd,
            origin_cwd,
            git_branch,
            git_dirty_count,
            session,
            start_error,
            snapshot,
            last_revision,
            last_content_fingerprint,
            transcript_list_state,
            render_rows: Vec::new(),
            render_row_fingerprints: Vec::new(),
            user_turn_row_indices: HashMap::new(),
            last_rows_session_id: None,
            cached_rows_revision: u64::MAX,
            cached_rows_settings_sig: (false, false, false, false, 0, 0, 0, 0),
            cached_rows_toggle_gen: u64::MAX,
            cached_rows_stream_gen: u64::MAX,
            cached_rows_rich_gen: u64::MAX,
            work_group_toggle_gen: 0,
            stream_reveal_gen: 0,
            rich_ui_gen: 0,
            active_rail_turn: None,
            last_emitted_sid: None,
            last_emitted_title: None,
            composer,
            composer_focused: true,
            pending_attachments: Vec::new(),
            attached_mentions: Vec::new(),
            mention_selected_idx: 0,
            cached_workspace_files: Vec::new(),
            workspace_files_loaded_cwd: None,
            quoted_excerpts: Vec::new(),
            confirm_restore_turn: None,
            transcript_search_open: false,
            transcript_search_input,
            transcript_search_matches: Vec::new(),
            transcript_search_cursor: 0,
            attachment_notice: None,
            transcript_image_cache: HashMap::new(),
            lightbox_image: None,
            prompt_history: Vec::new(),
            history_cursor: None,
            installed_skills: Vec::new(),
            slash_selected_idx: 0,
            slash_cycle_query: None,
            slash_programmatic_edit: false,
            slash_popover_scroll: ScrollHandle::new(),
            worker_scroll: ScrollHandle::new(),
            workers_hscroll: ScrollHandle::new(),
            overlay: ActiveOverlay::None,
            popover_anchors: PopoverAnchorBounds::default(),
            local_thinking_override: None,
            thinking_slider_bounds: Rc::new(Cell::new((0.0, 0.0))),
            thinking_drag_ratio: None,
            omp_compaction_cfg: (true, 40, 16_384),
            model_search_input,
            selected_provider_filter: None,
            history_search_input,
            history_sessions: Vec::new(),
            history_loading: true,
            history_this_workspace_only: true,
            history_selected_idx: 0,
            history_scroll: ScrollHandle::new(),
            mcp_add_open: false,
            mcp_name_input,
            mcp_target_input,
            mcp_new_transport: NewMcpTransportKind::Stdio,
            workers_dock_expanded: false,
            workers_seen_count: 0,
            worker_prompt_expanded: false,
            queue_expanded: false,
            last_queued_msg: None,
            pending_forked_context: None,
            inspecting_worker_id: None,
            inspecting_bg_job_id: None,
            expanded_read_groups: HashSet::new(),
            expanded_work_groups: HashSet::new(),
            collapsed_work_groups: HashSet::new(),
            copied_item: None,
            _copied_clear_task: None,
            diff_style_override: None,
            elicitation_answers: HashMap::new(),
            elicitation_text_inputs: HashMap::new(),
            elicitation_input_subs: HashMap::new(),
            elicitation_validation_error: HashMap::new(),
            plan_active_id: None,
            plan_card_mode: PlanCardMode::Preview,
            plan_edit_input,
            plan_revise_input,
            plan_save_path_input,
            plan_edit_dirty: false,
            plan_edit_seeding: false,
            plan_saved_notice: None,
            plan_last_saved_path: None,
            permission_mode,
            sandbox_mode,
            sandbox_network_access,
            pending_policy_restart: false,
            isolation_infra,
            layerfs_workspace: None,
            layerfs_busy: false,
            layerfs_feedback: None,
            anim_phase: 0.0,
            last_anim_frame: Instant::now(),
            stream_reveal_bytes: initial_stream_bytes,
            stream_reveal_scan_idx: initial_stream_scan_idx,
            has_catching_up_stream: false,
            is_tab_visible: true,
            has_unread_completion: false,
            was_working_last_check: false,
            last_emitted_activity: AgentPaneActivity::Idle,
            cached_user_turns,
            cached_user_positions,
            image_cache_scanned_len: 0,
            tool_preview_cache: std::cell::RefCell::new(HashMap::new()),
            rich_ui,
            session_wakeup_tx,
            _anim_clock_task: None,
            _poll_task: poll_task,
            _subs: subs,
        }
    }

    pub(crate) fn rich_ui_ref(&self) -> &RichBlockUiState {
        &self.rich_ui
    }

    pub(crate) fn rich_ui_mut(&mut self) -> &mut RichBlockUiState {
        self.rich_ui_gen = self.rich_ui_gen.wrapping_add(1);
        &mut self.rich_ui
    }

    pub(crate) fn flush_pending_text_view_remeasures(&mut self, cx: &mut Context<Self>) {
        let item_count = self.transcript_list_state.item_count();
        let rows: Vec<usize> = self
            .rich_ui
            .take_pending_remeasure_rows()
            .into_iter()
            .filter(|&row| row < item_count)
            .collect();
        if rows.is_empty() {
            return;
        }
        let mut i = 0;
        while i < rows.len() {
            let start = rows[i];
            let mut end = start + 1;
            while i + 1 < rows.len() && rows[i + 1] == end {
                i += 1;
                end += 1;
            }
            self.transcript_list_state.remeasure_items(start..end);
            i += 1;
        }
        cx.notify();
    }

    pub(crate) fn anim_phase_val(&self) -> f32 {
        self.anim_phase
    }

    pub fn set_forked_context(
        &mut self,
        context: String,
        turns: usize,
        cx: &mut Context<Self>,
    ) {
        if !context.trim().is_empty() {
            self.pending_forked_context = Some((context, turns));
            cx.notify();
        }
    }

    pub(crate) fn is_copied_key(&self, key: &str) -> bool {
        self.is_copied(key)
    }

    pub(crate) fn copy_text_with_feedback_pub(
        &mut self,
        key: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.copy_text_with_feedback(key, text, cx);
    }

    pub fn switch_agent_kind(&mut self, next: AgentKind, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        if self.agent_kind == next && self.session.is_some() {
            cx.notify();
            return;
        }
        self.agent_kind = next;
        self.last_emitted_sid = None;
        self.last_emitted_title = None;
        self.inspecting_worker_id = None;
        self.inspecting_bg_job_id = None;
        self.local_thinking_override = None;
        self.pending_policy_restart = false;
        self.stream_reveal_bytes.clear();
        self.respawn_session_with_policy(false, cx);
        cx.emit(AgentPaneEvent::AgentChanged {
            pane_id: self.pane_id,
            agent: next,
        });
        cx.notify();
    }

    pub fn session_id(&self) -> Option<String> {
        self.session
            .as_ref()
            .and_then(AgentSession::session_id)
            .or_else(|| self.snapshot.session_id.clone())
    }

    pub fn open_history_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::SessionHistory;
        self.history_selected_idx = 0;
        self.history_scroll.scroll_to_item(0);
        self.history_search_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        window.focus(&self.history_search_input.read(cx).focus_handle(cx), cx);
        self.refresh_history_sessions(cx);
        cx.notify();
    }

    pub fn start_new_conversation(&mut self, cx: &mut Context<Self>) {
        self.restart_session(cx);
    }

    pub fn refresh_history_sessions(&mut self, cx: &mut Context<Self>) {
        self.history_loading = true;
        let task = cx
            .background_executor()
            .spawn(async move { list_omp_sessions(None, false, 120) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |view, cx| {
                view.history_sessions = loaded;
                view.history_loading = false;
                let max_len = view.filtered_history_sessions(cx).len();
                if view.history_selected_idx >= max_len {
                    view.history_selected_idx = max_len.saturating_sub(1);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn filtered_history_sessions(&self, cx: &App) -> Vec<OmpSessionSummary> {
        let query = self
            .history_search_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        self.history_sessions
            .iter()
            .filter(|s| {
                if self.history_this_workspace_only && !s.matches_workspace(&self.cwd) {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let title = s.display_title().to_ascii_lowercase();
                let ws = s.workspace_label().to_ascii_lowercase();
                let model = s
                    .model
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let sid = s.session_id.to_ascii_lowercase();
                title.contains(&query)
                    || ws.contains(&query)
                    || model.contains(&query)
                    || sid.contains(&query)
            })
            .cloned()
            .collect()
    }

    fn resume_history_session(&mut self, summary: OmpSessionSummary, cx: &mut Context<Self>) {
        let target_cwd = if summary.cwd.is_dir() {
            summary.cwd.clone()
        } else {
            self.cwd.clone()
        };
        let target_sid = summary.session_id.clone();
        let target_title = summary.display_title();
        self.overlay = ActiveOverlay::None;

        if self.agent_kind != AgentKind::Omp {
            cx.emit(AgentPaneEvent::OpenHistoryInSplit {
                agent: AgentKind::Omp,
                cwd: target_cwd,
                session_id: target_sid,
            });
            cx.notify();
            return;
        }

        self.cwd = target_cwd.clone();
        self.inspecting_worker_id = None;
        self.inspecting_bg_job_id = None;
        self.stream_reveal_bytes.clear();
        self.last_emitted_sid = None;
        self.last_emitted_title = None;
        self.transcript_list_state.set_follow_mode(FollowMode::Tail);
        self.transcript_list_state.scroll_to_end();
        let (binary_override, servers) =
            collect_effective_mcp_servers(self.agent_kind, &self.cwd, cx);

        if let Some(sess) = &self.session
            && sess.agent_kind() == AgentKind::Omp
            && sess.load_session(&target_sid, target_cwd.clone(), Some(target_title), servers.clone())
        {
            self.poll_session(cx);
            cx.notify();
            return;
        }

        let policy = self.current_sandbox_policy(cx);
        self.session = None;
        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), self.pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        env_extra.extend(isolation_env_vars());
        match AgentSession::start(
            AgentKind::Omp,
            target_cwd,
            Some(target_sid),
            false,
            binary_override.as_deref(),
            servers.clone(),
            env_extra,
            policy,
        ) {
            Ok(sess) => {
                self.start_error = None;
                self.attach_session_wakeup(&sess);
                self.snapshot = sess.snapshot();
                self.last_revision = self.snapshot.revision;
                self.reset_transcript_caches();
                self.session = Some(sess);
            }
            Err(err) => {
                self.start_error = Some(err.to_string());
                let mut snap =
                    AgentTranscriptState::new(AgentKind::Omp, self.cwd.clone(), servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                self.snapshot = snap;
            }
        }
        cx.notify();
    }

    pub fn sync_mcp_servers_from_settings(&mut self, reconnect: bool, cx: &mut Context<Self>) {
        let (_, servers) = collect_effective_mcp_servers(self.agent_kind, &self.cwd, cx);
        self.snapshot.active_mcp_servers = servers.clone();
        if reconnect && let Some(sess) = &self.session {
            sess.reset_with_mcp_servers(servers);
            self.poll_session(cx);
        }
        cx.notify();
    }

    pub fn sync_sandbox_policy_from_settings(&mut self, cx: &mut Context<Self>) {
        let (perm, sb, net) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.agent_permission_mode,
                s.agent_sandbox_mode,
                s.agent_sandbox_network_access,
            )
        };
        if self.permission_mode == perm
            && self.sandbox_mode == sb
            && self.sandbox_network_access == net
        {
            return;
        }
        self.permission_mode = perm;
        self.sandbox_mode = sb;
        self.sandbox_network_access = net;
        if self.snapshot.status.is_busy() {
            self.pending_policy_restart = true;
        } else {
            self.respawn_session_with_policy(true, cx);
        }
        cx.notify();
    }

    fn current_sandbox_policy(&self, cx: &App) -> AgentSandboxPolicy {
        let mut policy = AgentSandboxPolicy::from_settings(&cx.global::<AppThemeState>().settings);
        policy.permission_mode = self.permission_mode;
        policy.sandbox_mode = self.sandbox_mode;
        policy.network_access = self.sandbox_network_access;
        policy
    }

    fn apply_sandbox_policy(
        &mut self,
        permission_mode: AgentPermissionMode,
        sandbox_mode: AgentSandboxMode,
        network_access: bool,
        cx: &mut Context<Self>,
    ) {
        if self.permission_mode == permission_mode
            && self.sandbox_mode == sandbox_mode
            && self.sandbox_network_access == network_access
        {
            return;
        }
        self.permission_mode = permission_mode;
        self.sandbox_mode = sandbox_mode;
        self.sandbox_network_access = network_access;
        cx.emit(AgentPaneEvent::UpdateSandboxPolicy {
            permission_mode,
            sandbox_mode,
            network_access,
        });
        if self.snapshot.status.is_busy() {
            self.pending_policy_restart = true;
        } else {
            self.respawn_session_with_policy(true, cx);
        }
        cx.notify();
    }

    fn respawn_session_with_policy(&mut self, resume_existing: bool, cx: &mut Context<Self>) {
        let (binary_override, servers) = collect_effective_mcp_servers(self.agent_kind, &self.cwd, cx);
        let policy = self.current_sandbox_policy(cx);
        let resume_sid = if resume_existing && self.has_conversation() {
            self.session_id()
        } else {
            None
        };
        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), self.pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        env_extra.extend(isolation_env_vars());
        self.pending_policy_restart = false;

        // Drop the old session first so the previous process exits cleanly before respawning.
        self.session = None;
        match AgentSession::start(
            self.agent_kind,
            self.cwd.clone(),
            resume_sid,
            false,
            binary_override.as_deref(),
            servers.clone(),
            env_extra,
            policy,
        ) {
            Ok(sess) => {
                self.start_error = None;
                self.attach_session_wakeup(&sess);
                let next_snap = sess.snapshot();
                self.last_revision = next_snap.revision;
                // Keep existing visible transcript while session resume reconnects cleanly.
                if !resume_existing || !self.has_conversation() {
                    self.snapshot = next_snap;
                    self.reset_transcript_caches();
                }
                self.session = Some(sess);
            }
            Err(err) => {
                self.start_error = Some(err.to_string());
                let mut snap =
                    AgentTranscriptState::new(self.agent_kind, self.cwd.clone(), servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                self.snapshot = snap;
            }
        }
    }

    pub fn checkpoint_handle(&self) -> Option<AgentCheckpointHandle> {
        self.session.as_ref().map(|s| s.checkpoint_handle())
    }

    pub fn checkpoints_snapshot(&self) -> &SessionCheckpointStore {
        &self.snapshot.checkpoints
    }

    pub fn set_composer_draft(
        &mut self,
        draft: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.update(cx, |st, cx| {
            st.set_value(draft, window, cx);
        });
        self.composer.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn open_transcript_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transcript_search_open = true;
        self.recompute_transcript_search_matches(cx);
        self.transcript_search_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn ensure_workspace_files_loaded(&mut self, cx: &mut Context<Self>) {
        if self.workspace_files_loaded_cwd.as_ref() == Some(&self.cwd)
            && !self.cached_workspace_files.is_empty()
        {
            return;
        }
        self.workspace_files_loaded_cwd = Some(self.cwd.clone());
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { collect_workspace_file_candidates(&cwd, 400) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.cached_workspace_files = files;
                cx.notify();
            });
        })
        .detach();
    }

    fn recompute_transcript_search_matches(&mut self, cx: &mut Context<Self>) {
        let q = self
            .transcript_search_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        self.transcript_search_matches.clear();
        self.transcript_search_cursor = 0;
        if q.is_empty() {
            return;
        }
        for (row_idx, spec) in self.render_rows.iter().enumerate() {
            let matches_row = match spec {
                TranscriptRowSpec::Item { item_idx, .. } => self
                    .snapshot
                    .items
                    .get(*item_idx)
                    .is_some_and(|it| transcript_item_contains(it, &q)),
                TranscriptRowSpec::FoldedWorkGroup {
                    start_idx, end_idx, ..
                }
                | TranscriptRowSpec::GroupedReads {
                    start_idx, end_idx, ..
                } => self
                    .snapshot
                    .items
                    .get(*start_idx..*end_idx)
                    .is_some_and(|slice| slice.iter().any(|it| transcript_item_contains(it, &q))),
                TranscriptRowSpec::BottomPad => false,
            };
            if matches_row {
                self.transcript_search_matches.push(row_idx);
            }
        }
        if let Some(&first_row) = self.transcript_search_matches.first() {
            self.transcript_list_state.scroll_to(ListOffset {
                item_ix: first_row,
                offset_in_item: px(0.0),
            });
        }
    }

    fn step_transcript_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.transcript_search_matches.len();
        if len == 0 {
            return;
        }
        let next = if delta < 0 {
            (self.transcript_search_cursor + len - 1) % len
        } else {
            (self.transcript_search_cursor + 1) % len
        };
        self.transcript_search_cursor = next;
        let row_idx = self.transcript_search_matches[next];
        self.transcript_list_state.scroll_to(ListOffset {
            item_ix: row_idx,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    fn attach_session_wakeup(&self, sess: &AgentSession) {
        let tx = self.session_wakeup_tx.clone();
        sess.set_wakeup(Arc::new(move || {
            let _ = tx.try_send(());
        }));
    }

    fn reset_transcript_caches(&mut self) {
        self.stream_reveal_bytes.clear();
        for it in &self.snapshot.items {
            match it {
                AgentTranscriptItem::Assistant { id, text }
                | AgentTranscriptItem::Thinking { id, text, .. } => {
                    self.stream_reveal_bytes
                        .insert(id.clone(), text.len() as f32);
                }
                _ => {}
            }
        }
        self.stream_reveal_scan_idx = self.snapshot.items.len();
        self.has_catching_up_stream = false;
        self.image_cache_scanned_len = 0;
        self.cached_rows_revision = u64::MAX;
        self.tool_preview_cache.borrow_mut().clear();
        self.rich_ui.clear_render_caches();
        self.rebuild_transcript_caches();
    }

    fn rebuild_transcript_caches(&mut self) {
        let (turns, positions) = compute_user_turns_index(&self.snapshot.items);
        self.cached_user_turns = turns;
        self.cached_user_positions = positions;
        self.sync_transcript_image_cache();
        if self.snapshot.items.len() < self.stream_reveal_scan_idx {
            self.stream_reveal_scan_idx = 0;
        }
        let mut tc_cache = self.tool_preview_cache.borrow_mut();
        if tc_cache.len() > 256 {
            tc_cache.clear();
        }
    }

    /// Returns the pane's live activity state (`NeedsInput` > `Working` > `Done` > `Idle`).
    pub fn activity_state(&self) -> AgentPaneActivity {
        if matches!(self.snapshot.status, AgentRunStatus::WaitingApproval) {
            return AgentPaneActivity::NeedsInput;
        }
        if self.is_actively_working() {
            AgentPaneActivity::Working
        } else if self.has_unread_completion {
            AgentPaneActivity::Done
        } else {
            AgentPaneActivity::Idle
        }
    }

    fn is_actively_working(&self) -> bool {
        let has_running_tool = self.snapshot.items.iter().rev().take(8).any(|it| {
            matches!(
                it,
                AgentTranscriptItem::Tool(tc) if tc.status == AgentToolStatus::Running
            )
        });
        matches!(self.snapshot.status, AgentRunStatus::Streaming)
            || has_running_tool
            || self.snapshot.active_subagent_count() > 0
            || self.running_background_jobs_count() > 0
            || self.rich_ui.has_running_scripts()
            || self.layerfs_busy
    }

    fn emit_activity_if_changed(&mut self, cx: &mut Context<Self>) {
        let working_now = self.is_actively_working();
        let needs_input = matches!(self.snapshot.status, AgentRunStatus::WaitingApproval);
        if working_now {
            self.has_unread_completion = false;
        } else if self.was_working_last_check && !needs_input {
            self.has_unread_completion = true;
        }
        self.was_working_last_check = working_now;
        let cur = self.activity_state();
        if cur != self.last_emitted_activity {
            self.last_emitted_activity = cur;
            cx.emit(AgentPaneEvent::ActivityChanged);
        }
    }

    pub fn set_tab_visible(&mut self, visible: bool) {
        self.is_tab_visible = visible;
        if !visible {
            self._anim_clock_task = None;
        }
    }

    fn ensure_anim_clock(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active {
            self._anim_clock_task = None;
            return;
        }
        if self._anim_clock_task.is_some() {
            return;
        }
        // Coalesced ~30Hz frame clock while streaming or running workers/scripts.
        // Automatically stops the instant activity settles -> 0 FPS when idle.
        self._anim_clock_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let keep_running = this
                    .update(cx, |view, cx| {
                        let is_streaming = view.snapshot.status.is_busy();
                        let has_workers = view.snapshot.active_subagent_count() > 0
                            || view.running_background_jobs_count() > 0;
                        let has_scripts = view.rich_ui.has_running_scripts();
                        view.emit_activity_if_changed(cx);
                        let active_now = view.is_tab_visible
                            && (is_streaming
                                || view.has_catching_up_stream
                                || has_workers
                                || has_scripts
                                || view.layerfs_busy);
                        if !active_now {
                            view._anim_clock_task = None;
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.active_rail_turn = None;
        self.transcript_list_state.set_follow_mode(FollowMode::Tail);
        self.transcript_list_state.scroll_to_end();
        cx.notify();
    }

    /// Called by `ShellView` whenever a tab containing this agent pane becomes active.
    /// Clears any unread `Done` badge when switching into this tab while preserving the user's
    /// scroll position if scrolled up.
    pub fn on_tab_activated(&mut self, cx: &mut Context<Self>) {
        if !self.is_tab_visible {
            self.has_unread_completion = false;
        }
        self.is_tab_visible = true;
        self.active_rail_turn = None;
        let _ = self.sync_session_snapshot(cx);
        self.emit_activity_if_changed(cx);
        if self.transcript_list_state.is_following_tail() {
            self.transcript_list_state.scroll_to_end();
        }
        cx.notify();
    }

    fn refresh_installed_skills(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let task = cx
            .background_executor()
            .spawn(async move { scan_installed_omp_skills(Some(&cwd)) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |view, cx| {
                view.installed_skills = loaded;
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_composer_slash_tab(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur_val = self.composer.read(cx).value().to_string();
        if let Some((start_idx, mq)) = extract_active_mention_query(&cur_val) {
            let candidates = self.matching_mention_candidates(&mq);
            if !candidates.is_empty() {
                let idx = self.mention_selected_idx.min(candidates.len() - 1);
                let chosen = candidates[idx].0.clone();
                self.accept_composer_mention(chosen, start_idx, window, cx);
                return;
            }
        }
        let query = self
            .slash_cycle_query
            .clone()
            .unwrap_or_else(|| cur_val.clone());
        let matches =
            matching_slash_commands(&query, &self.snapshot.slash_commands, &self.installed_skills);
        if matches.is_empty() {
            cx.propagate();
            return;
        }
        let next_idx = if self.slash_cycle_query.is_some() {
            if backwards {
                (self.slash_selected_idx + matches.len() - 1) % matches.len()
            } else {
                (self.slash_selected_idx + 1) % matches.len()
            }
        } else {
            self.slash_cycle_query = Some(cur_val);
            self.slash_selected_idx.min(matches.len() - 1)
        };
        self.slash_selected_idx = next_idx;
        if let Some(chosen) = matches.get(next_idx) {
            let filled = if chosen.name.eq_ignore_ascii_case("skill") {
                "/skill:".to_string()
            } else {
                format!("/{}", chosen.name)
            };
            self.slash_programmatic_edit = true;
            self.composer.update(cx, |st, cx| {
                st.set_value(filled, window, cx);
            });
            self.slash_popover_scroll.scroll_to_item(next_idx);
            cx.notify();
        }
    }

    fn handle_composer_slash_arrow(
        &mut self,
        delta: isize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur_val = self.composer.read(cx).value().to_string();
        if let Some((_, mq)) = extract_active_mention_query(&cur_val) {
            let candidates = self.matching_mention_candidates(&mq);
            if !candidates.is_empty() {
                let len = candidates.len();
                let cur = self.mention_selected_idx.min(len - 1);
                let next = if delta < 0 {
                    (cur + len - 1) % len
                } else {
                    (cur + 1) % len
                };
                self.mention_selected_idx = next;
                cx.notify();
                return;
            }
        }
        let query = self
            .slash_cycle_query
            .clone()
            .unwrap_or_else(|| cur_val.clone());
        let matches =
            matching_slash_commands(&query, &self.snapshot.slash_commands, &self.installed_skills);
        if matches.is_empty() {
            cx.propagate();
            return;
        }
        let len = matches.len();
        let cur = self.slash_selected_idx.min(len - 1);
        let next = if delta < 0 {
            (cur + len - 1) % len
        } else {
            (cur + 1) % len
        };
        self.slash_selected_idx = next;
        self.slash_popover_scroll.scroll_to_item(next);
        cx.notify();
    }

    fn apply_thinking_level(&mut self, think_id: &str, value: &str, cx: &mut Context<Self>) {
        if self.local_thinking_override.as_deref() == Some(value) {
            return;
        }
        self.local_thinking_override = Some(value.to_string());
        if let Some(sess) = &self.session {
            sess.set_config_option(think_id, value);
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn copy_text_with_feedback(&mut self, key: impl Into<String>, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let expire_at = Instant::now() + Duration::from_millis(1600);
        self.copied_item = Some((key.into(), expire_at));
        self._copied_clear_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1650))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view
                    .copied_item
                    .as_ref()
                    .is_some_and(|(_, exp)| Instant::now() >= *exp)
                {
                    view.copied_item = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn is_copied(&self, key: &str) -> bool {
        self.copied_item
            .as_ref()
            .is_some_and(|(k, exp)| k == key && Instant::now() < *exp)
    }

    /// Incrementally pulls any newer session snapshot without deep-cloning unchanged history.
    fn sync_session_snapshot(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;

        if let Some(sess) = &self.session {
            if let Some(alert) = sess.take_pending_alert() {
                cx.emit(AgentPaneEvent::Alert {
                    pane_id: self.pane_id,
                    agent: self.agent_kind,
                    alert,
                });
            }
            if sess.sync_snapshot_into(&mut self.snapshot) {
                self.last_revision = self.snapshot.revision;
                self.rebuild_transcript_caches();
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
                let effective_title = self
                    .snapshot
                    .session_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && !term_core::is_generic_agent_title(t))
                    .map(str::to_string);
                if effective_title != self.last_emitted_title {
                    self.last_emitted_title = effective_title.clone();
                    cx.emit(AgentPaneEvent::TitleChanged {
                        pane_id: self.pane_id,
                        title: effective_title,
                    });
                }
                let new_fp = transcript_content_fingerprint(&self.snapshot);
                self.last_content_fingerprint = new_fp;
                // Auto-expand the fused Tasks shelf smoothly when a new subagent or background
                // job spawns, without fighting manual collapse for already-seen threads.
                let total_tasks =
                    self.snapshot.subagents.len() + self.running_background_jobs_count();
                if total_tasks == 0 {
                    self.workers_seen_count = 0;
                } else if total_tasks > self.workers_seen_count {
                    let had_running = self.snapshot.active_subagent_count() > 0
                        || self.running_background_jobs_count() > 0;
                    self.workers_seen_count = total_tasks;
                    if had_running {
                        self.workers_dock_expanded = true;
                        // Active subagents are ordered first on the LEFT.
                        self.workers_hscroll.scroll_to_item(0);
                    }
                }
                changed = true;
            }
        }
        if self.pending_policy_restart && !self.snapshot.status.is_busy() {
            self.respawn_session_with_policy(true, cx);
            changed = true;
        }
        self.emit_activity_if_changed(cx);
        changed
    }

    fn poll_session(&mut self, cx: &mut Context<Self>) {
        if self.sync_session_snapshot(cx) {
            cx.notify();
        }
    }

    /// Advances smooth streaming reveal cursors for active tail Assistant & Thinking blocks
    /// without scanning settled historical items. Returns `true` while any item is still catching up.
    fn advance_smooth_stream(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let is_streaming = self.snapshot.status.is_busy();
        let len = self.snapshot.items.len();
        if !is_streaming && !self.has_catching_up_stream && self.stream_reveal_scan_idx >= len {
            return false;
        }

        // Only inspect from the earliest unsettled item (or the tail item while streaming).
        let start = self
            .stream_reveal_scan_idx
            .min(len.saturating_sub(1));
        let mut first_unsettled = len;
        let mut catching_up = false;

        let mut any_byte_changed = false;
        for (idx, item) in self.snapshot.items.iter().enumerate().skip(start) {
            let (id, full_len) = match item {
                AgentTranscriptItem::Assistant { id, text }
                | AgentTranscriptItem::Thinking { id, text, .. } => (id, text.len()),
                _ => continue,
            };
            let target = full_len as f32;
            if reduce_motion {
                if self.stream_reveal_bytes.get(id.as_str()).copied() != Some(target) {
                    self.stream_reveal_bytes.insert(id.clone(), target);
                    any_byte_changed = true;
                }
                continue;
            }
            if let Some(cur) = self.stream_reveal_bytes.get_mut(id.as_str()) {
                let prev_floor = cur.floor() as usize;
                if *cur > target {
                    *cur = target;
                } else if *cur < target {
                    let lag = target - *cur;
                    let rate = (180.0 + lag * 8.5).clamp(180.0, 3200.0);
                    *cur = (*cur + rate * dt).min(target);
                    if target - *cur <= 1.0 {
                        *cur = target;
                    } else {
                        catching_up = true;
                        first_unsettled = first_unsettled.min(idx);
                    }
                }
                if cur.floor() as usize != prev_floor {
                    any_byte_changed = true;
                }
            } else {
                let init = if is_streaming { 0.0 } else { target };
                self.stream_reveal_bytes.insert(id.clone(), init);
                any_byte_changed = true;
                if init < target {
                    catching_up = true;
                    first_unsettled = first_unsettled.min(idx);
                }
            }
        }
        if any_byte_changed {
            self.stream_reveal_gen = self.stream_reveal_gen.wrapping_add(1);
        }

        self.has_catching_up_stream = catching_up;
        self.stream_reveal_scan_idx = if catching_up {
            first_unsettled
        } else if is_streaming {
            len.saturating_sub(1)
        } else {
            len
        };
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
                    | AgentTranscriptItem::Irc { .. }
            )
        })
    }

    fn open_attach_image_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach Images".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |view, window, cx| {
                crate::browser_pane::ensure_gpui_first_responder(window, true);
                if let Ok(Ok(Some(paths))) = picked
                    && !paths.is_empty()
                {
                    view.attach_paths(paths, window, cx);
                } else {
                    view.composer.read(cx).focus_handle(cx).focus(window, cx);
                }
            });
        })
        .detach();
    }

    fn attach_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let loaded: Vec<Result<AgentImageAttachment, String>> = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| load_image_attachment_from_path(&p).map_err(|e| e.to_string()))
                        .collect()
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                let mut added = 0usize;
                let mut first_err: Option<String> = None;
                for res in loaded {
                    match res {
                        Ok(att) => {
                            view.pending_attachments.push(ComposerAttachment::from_core(att));
                            added += 1;
                        }
                        Err(err) => {
                            if first_err.is_none() {
                                first_err = Some(err);
                            }
                        }
                    }
                }
                if let Some(err) = first_err {
                    view.attachment_notice = Some((err, Instant::now()));
                } else if added > 0 {
                    view.attachment_notice = None;
                }
                if added > 0 {
                    view.composer_focused = true;
                    view.composer.read(cx).focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_composer_paste(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut added = 0usize;
        let mut first_err: Option<String> = None;
        let mut saw_image_attempt = false;

        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(img_data) => {
                    saw_image_attempt = true;
                    let ext = img_data.format.extension();
                    let idx = self.pending_attachments.len() + 1;
                    let name = format!("pasted-image-{idx}.{ext}");
                    match image_attachment_from_bytes(
                        name,
                        Some(img_data.format.mime_type()),
                        img_data.bytes.clone(),
                    ) {
                        Ok(att) => {
                            self.pending_attachments
                                .push(ComposerAttachment::from_core(att));
                            added += 1;
                        }
                        Err(err) => {
                            if first_err.is_none() {
                                first_err = Some(err.to_string());
                            }
                        }
                    }
                }
                ClipboardEntry::ExternalPaths(ext_paths) => {
                    let image_candidates: Vec<&PathBuf> = ext_paths
                        .paths()
                        .iter()
                        .filter(|p| {
                            p.is_file()
                                && p.extension()
                                    .and_then(|e| e.to_str())
                                    .map(|e| {
                                        matches!(
                                            e.to_ascii_lowercase().as_str(),
                                            "png"
                                                | "jpg"
                                                | "jpeg"
                                                | "webp"
                                                | "gif"
                                                | "bmp"
                                                | "tif"
                                                | "tiff"
                                                | "heic"
                                                | "heif"
                                        )
                                    })
                                    .unwrap_or(false)
                        })
                        .collect();
                    if !image_candidates.is_empty() {
                        saw_image_attempt = true;
                        for path in image_candidates {
                            match load_image_attachment_from_path(path) {
                                Ok(att) => {
                                    self.pending_attachments
                                        .push(ComposerAttachment::from_core(att));
                                    added += 1;
                                }
                                Err(err) => {
                                    if first_err.is_none() {
                                        first_err = Some(err.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }

        if !saw_image_attempt {
            return false;
        }
        if let Some(err) = first_err {
            self.attachment_notice = Some((err, Instant::now()));
        } else if added > 0 {
            self.attachment_notice = None;
        }
        if added > 0 {
            self.composer_focused = true;
            if !self.composer.read(cx).focus_handle(cx).is_focused(window) {
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        cx.notify();
        true
    }

    fn remove_pending_attachment(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.pending_attachments.len();
        self.pending_attachments.retain(|att| att.data.id != id);
        if self.pending_attachments.len() != before {
            if self.pending_attachments.is_empty() {
                self.attachment_notice = None;
            }
            cx.notify();
        }
    }

    fn sync_transcript_image_cache(&mut self) {
        if self.snapshot.items.len() < self.image_cache_scanned_len {
            self.image_cache_scanned_len = 0;
        }
        for item in self.snapshot.items.iter().skip(self.image_cache_scanned_len) {
            if let AgentTranscriptItem::User { images, .. } = item {
                for att in images {
                    self.transcript_image_cache
                        .entry(att.id.clone())
                        .or_insert_with(|| {
                            let fmt = ImageFormat::from_mime_type(&att.mime_type)
                                .unwrap_or(ImageFormat::Png);
                            Arc::new(GpuiImage::from_bytes(fmt, att.bytes.clone()))
                        });
                }
            }
        }
        self.image_cache_scanned_len = self.snapshot.items.len();
    }

    fn submit_composer(
        &mut self,
        send_immediately: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().trim().to_string();
        let has_images = !self.pending_attachments.is_empty();
        let is_busy = matches!(
            self.snapshot.status,
            AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
        );

        // Empty Enter while busy:
        // - If a message is already in "steering" (or Cmd/Opt+Enter), interrupt the active turn
        //   and immediately move that message into the session as the active user turn.
        // - Otherwise, if there are queued messages, promote the queued message into steering.
        if text.is_empty() && !has_images {
            if is_busy && !self.snapshot.queued_messages.is_empty() {
                let has_steering = self.snapshot.queued_messages.iter().any(|q| q.is_steering);
                if let Some(sess) = &self.session {
                    if has_steering || send_immediately {
                        self.last_queued_msg = None;
                        sess.interrupt_and_send_queued(None);
                    } else if self.snapshot.pending_queued_count() > 0 {
                        let target_id = self.last_queued_msg.take().and_then(|(id, at)| {
                            (at.elapsed() <= Duration::from_millis(1500)).then_some(id)
                        });
                        sess.promote_queued_message(target_id.as_deref());
                    }
                    self.poll_session(cx);
                    cx.notify();
                }
            }
            return;
        }

        if !text.is_empty()
            && self.prompt_history.last().map(String::as_str) != Some(text.as_str())
        {
            self.prompt_history.push(text.clone());
            if self.prompt_history.len() > 64 {
                self.prompt_history.remove(0);
            }
        }
        let active_slash_idx = self.slash_selected_idx;
        let active_slash_query = self.slash_cycle_query.take();
        self.slash_selected_idx = 0;
        self.history_cursor = None;
        self.attachment_notice = None;
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });

        // 1. Direct local bash execution (`!cmd`, `!!cmd`, `/bash cmd`, `/sh cmd`)
        if !has_images
            && self.attached_mentions.is_empty()
            && self.quoted_excerpts.is_empty()
            && let Some(bash) = parse_direct_bash_command(&text)
        {
            self.overlay = ActiveOverlay::None;
            self.inspecting_worker_id = None;
            self.inspecting_bg_job_id = None;
            self.active_rail_turn = None;
            if let Some(sess) = &self.session {
                sess.run_local_bash(
                    &bash.command,
                    &bash.display_text,
                    bash.include_in_context,
                );
                self.poll_session(cx);
                self.transcript_list_state.set_follow_mode(FollowMode::Tail);
                self.transcript_list_state.scroll_to_end();
            } else {
                cx.emit(AgentPaneEvent::RunInTerminal {
                    command: bash.command,
                });
            }
            cx.notify();
            return;
        }

        // 2. Local TermEmu slash commands (`/session`, `/skill`, `/model`, etc.)
        if !has_images
            && let Some(action) = parse_local_slash_command(&text)
        {
            self.execute_local_slash_action(action, window, cx);
            return;
        }

        // 3. Skill invocation (`/skill:<name> [args]`, `/skill <name> [args]`, `/<skill-name> [args]`)
        let (display_text, wire_text) = if let Some(resolved) = resolve_skill_invocation(
            &text,
            &self.installed_skills,
            &self.snapshot.slash_commands,
            self.agent_kind,
        ) {
            (resolved.display_text, resolved.wire_text)
        } else if !has_images
            && text.starts_with('/')
            && !text.contains(' ')
            && !text.contains('\n')
        {
            // Partial slash prefix (e.g. `/ses` or `/pon`) resolves to the highlighted popover item
            // unless it already matches a live backend slash command verbatim.
            let typed_name = text.trim_start_matches('/');
            let is_exact_live = self
                .snapshot
                .slash_commands
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(typed_name));
            if !is_exact_live {
                let query = active_slash_query.as_deref().unwrap_or(&text);
                let matches = matching_slash_commands(
                    query,
                    &self.snapshot.slash_commands,
                    &self.installed_skills,
                );
                if let Some(sel) = matches.get(active_slash_idx.min(matches.len().saturating_sub(1)))
                {
                    let expanded_cmd = format!("/{}", sel.name);
                    if let Some(action) = parse_local_slash_command(&expanded_cmd) {
                        self.execute_local_slash_action(action, window, cx);
                        return;
                    }
                    if let Some(resolved) = resolve_skill_invocation(
                        &expanded_cmd,
                        &self.installed_skills,
                        &self.snapshot.slash_commands,
                        self.agent_kind,
                    ) {
                        (resolved.display_text, resolved.wire_text)
                    } else {
                        (expanded_cmd.clone(), expanded_cmd)
                    }
                } else {
                    (text.clone(), text.clone())
                }
            } else {
                (text.clone(), text.clone())
            }
        } else {
            (text.clone(), text.clone())
        };

        let (final_display, final_wire) =
            self.decorate_prompt_with_mentions_and_quotes(display_text, wire_text);

        let images: Vec<AgentImageAttachment> = self
            .pending_attachments
            .drain(..)
            .map(|att| {
                self.transcript_image_cache
                    .entry(att.data.id.clone())
                    .or_insert(att.preview);
                att.data
            })
            .collect();
        self.has_unread_completion = false;
        let has_running_subagent = self.snapshot.active_subagent_count() > 0;
        if is_busy {
            if let Some(sess) = &self.session {
                self.overlay = ActiveOverlay::None;
                if send_immediately || has_running_subagent {
                    self.last_queued_msg = None;
                    sess.send_steering_with_display(&final_display, &final_wire, images, true);
                } else if let Some(queued_id) =
                    sess.queue_message_with_display(&final_display, &final_wire, images)
                {
                    self.last_queued_msg = Some((queued_id, Instant::now()));
                    self.queue_expanded = true;
                }
                self.poll_session(cx);
                cx.notify();
            }
        } else {
            self.last_queued_msg = None;
            self.send_prompt_with_display_and_images(&final_display, &final_wire, images, cx);
        }
    }

    fn decorate_prompt_with_mentions_and_quotes(
        &mut self,
        display_text: String,
        wire_text: String,
    ) -> (String, String) {
        let quotes = std::mem::take(&mut self.quoted_excerpts);
        let mentions = std::mem::take(&mut self.attached_mentions);
        if quotes.is_empty() && mentions.is_empty() {
            return (display_text, wire_text);
        }
        let mut wire_prefix = String::new();
        let mut display_prefix = String::new();
        for q in &quotes {
            let quoted_lines = q
                .text
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            wire_prefix.push_str(&format!("{quoted_lines}\n\n"));
            let preview_line = q.text.lines().next().unwrap_or("").trim();
            let short: String = preview_line.chars().take(80).collect();
            display_prefix.push_str(&format!("> {short}\n\n"));
        }
        if !mentions.is_empty() {
            let tag_line = mentions
                .iter()
                .map(ComposerMention::label)
                .collect::<Vec<_>>()
                .join(" ");
            display_prefix.push_str(&format!("[{tag_line}]\n"));
            for m in &mentions {
                if let Some(block) = resolve_composer_mention_context(m, &self.cwd) {
                    wire_prefix.push_str(&block);
                    wire_prefix.push_str("\n\n");
                }
            }
        }
        (
            format!("{display_prefix}{display_text}"),
            format!("{wire_prefix}{wire_text}"),
        )
    }

    fn matching_mention_candidates(&self, query: &str) -> Vec<(ComposerMention, String)> {
        let q = query.trim().to_ascii_lowercase();
        let mut out: Vec<(ComposerMention, String)> = Vec::new();
        let builtins = [
            (
                ComposerMention::GitDiff { staged: false },
                "diff",
                "Working tree git diff",
            ),
            (
                ComposerMention::GitDiff { staged: true },
                "staged",
                "Staged git diff",
            ),
            (
                ComposerMention::GitBranch,
                "branch",
                "Current branch & recent commits",
            ),
            (
                ComposerMention::WorkspaceStatus,
                "terminal",
                "Workspace directory & git status summary",
            ),
        ];
        for (m, name, desc) in builtins {
            if q.is_empty() || name.contains(&q) || desc.to_ascii_lowercase().contains(&q) {
                out.push((m, desc.to_string()));
            }
        }
        let mut file_hits = 0usize;
        for rel in &self.cached_workspace_files {
            if file_hits >= 16 {
                break;
            }
            if q.is_empty() || rel.to_ascii_lowercase().contains(&q) {
                out.push((
                    ComposerMention::File {
                        rel_path: rel.clone(),
                    },
                    rel.clone(),
                ));
                file_hits += 1;
            }
        }
        out
    }

    fn accept_composer_mention(
        &mut self,
        mention: ComposerMention,
        at_byte_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.composer.read(cx).value().to_string();
        let prefix = cur.get(..at_byte_idx).unwrap_or("");
        self.slash_programmatic_edit = true;
        self.composer.update(cx, |st, cx| {
            st.set_value(prefix.to_string(), window, cx);
        });
        if !self.attached_mentions.iter().any(|m| m.key() == mention.key()) {
            self.attached_mentions.push(mention);
        }
        self.mention_selected_idx = 0;
        cx.notify();
    }

    pub fn send_prompt_text_pub(&mut self, text: &str, cx: &mut Context<Self>) {
        self.send_prompt_text(text, cx);
    }

    fn send_prompt_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.send_prompt_with_display_and_images(text, text, Vec::new(), cx);
    }

    fn send_prompt_with_display_and_images(
        &mut self,
        display_text: &str,
        wire_text: &str,
        images: Vec<AgentImageAttachment>,
        cx: &mut Context<Self>,
    ) {
        if let Some(sess) = &self.session {
            self.has_unread_completion = false;
            self.overlay = ActiveOverlay::None;
            self.inspecting_worker_id = None;
            self.inspecting_bg_job_id = None;
            self.active_rail_turn = None;
            let effective_wire = if let Some((fork_ctx, _)) = self.pending_forked_context.take() {
                format!("{fork_ctx}\n\n{wire_text}")
            } else {
                wire_text.to_string()
            };
            sess.send_prompt_with_display(display_text, &effective_wire, images);
            self.poll_session(cx);
            self.transcript_list_state.set_follow_mode(FollowMode::Tail);
            self.transcript_list_state.scroll_to_end();
            cx.notify();
        }
    }

    fn execute_local_slash_action(
        &mut self,
        action: LocalSlashAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            LocalSlashAction::SwitchToCli => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::SwitchToCli {
                    pane_id: self.pane_id,
                    agent: self.agent_kind,
                    session_id: self.session_id(),
                });
            }
            LocalSlashAction::OpenAgentSwitcher => {
                self.overlay = if self.overlay == ActiveOverlay::AgentSwitcher {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::AgentSwitcher
                };
            }
            LocalSlashAction::SwitchAgent(kind) => {
                self.switch_agent_kind(kind, cx);
                return;
            }
            LocalSlashAction::SetAcpDefault => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::SetAgentInterface(
                    AgentInterfaceMode::AcpFrontend,
                ));
            }
            LocalSlashAction::OpenMcp => {
                self.overlay = if self.overlay == ActiveOverlay::McpDrawer {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::McpDrawer
                };
            }
            LocalSlashAction::OpenLayerFs => {
                self.overlay = if self.overlay == ActiveOverlay::WorkspacePopover {
                    ActiveOverlay::None
                } else {
                    self.isolation_infra = detect_isolation_infra();
                    ActiveOverlay::WorkspacePopover
                };
            }
            LocalSlashAction::OpenSandbox => {
                self.overlay = if self.overlay == ActiveOverlay::SandboxPopover {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::SandboxPopover
                };
            }
            LocalSlashAction::OpenSettings => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::OpenAgentSettings);
            }
            LocalSlashAction::NewConversation => {
                self.restart_session(cx);
                return;
            }
            LocalSlashAction::OpenHistory => {
                if self.overlay == ActiveOverlay::SessionHistory {
                    self.overlay = ActiveOverlay::None;
                } else {
                    self.open_history_overlay(window, cx);
                    return;
                }
            }
            LocalSlashAction::ShowSessionInfo => {
                self.overlay = ActiveOverlay::None;
                let sid = self
                    .session_id()
                    .unwrap_or_else(|| "(not connected yet)".to_string());
                let title = self
                    .snapshot
                    .session_title
                    .as_deref()
                    .unwrap_or("Untitled session");
                let model = self
                    .snapshot
                    .config_option("model")
                    .map(|o| o.current_label().to_string())
                    .unwrap_or_else(|| "default".to_string());
                let effort = self
                    .local_thinking_override
                    .clone()
                    .or_else(|| {
                        self.snapshot
                            .config_option("thought_level")
                            .map(|o| o.current_value.clone())
                    })
                    .unwrap_or_else(|| "default".to_string());
                let turns = self
                    .snapshot
                    .items
                    .iter()
                    .filter(|it| matches!(it, AgentTranscriptItem::User { .. }))
                    .count();
                let ctx_line = if self.snapshot.usage.context_window > 0 {
                    format!(
                        "{} / {} ({}%)",
                        format_tokens(self.snapshot.usage.context_tokens),
                        format_tokens(self.snapshot.usage.context_window),
                        self.snapshot.usage.context_percent()
                    )
                } else {
                    format!("{} tokens", format_tokens(self.snapshot.usage.context_tokens))
                };
                let info = format!(
                    "Session: {sid}\nTitle: {title}\nAgent: {} · Model: {model} · Effort: {effort}\nWorkspace: {}\nTurns: {turns} · Context: {ctx_line} · Cost: ${:.4}\nTip: `/session` opens the session switcher · `/session new` starts fresh",
                    self.agent_kind.display_name(),
                    self.cwd.display(),
                    self.snapshot.usage.cost_usd
                );
                if let Some(sess) = &self.session {
                    sess.push_notice(info, false);
                    self.poll_session(cx);
                    self.jump_to_latest(cx);
                }
            }
            LocalSlashAction::ListSkills => {
                self.overlay = ActiveOverlay::None;
                self.refresh_installed_skills(cx);
                let mut seen: HashSet<String> = HashSet::new();
                let mut lines: Vec<String> = Vec::new();
                for sk in &self.installed_skills {
                    let key = sk.skill_id.to_ascii_lowercase();
                    if seen.insert(key) {
                        let desc = sk
                            .description
                            .as_deref()
                            .unwrap_or("")
                            .lines()
                            .next()
                            .unwrap_or("")
                            .trim();
                        let short: String = desc.chars().take(100).collect();
                        if short.is_empty() {
                            lines.push(format!("• /skill:{}  (or /{})", sk.skill_id, sk.skill_id));
                        } else {
                            lines.push(format!("• /skill:{} — {short}", sk.skill_id));
                        }
                    }
                }
                for cmd in &self.snapshot.slash_commands {
                    if let Some(name) = cmd.name.strip_prefix("skill:") {
                        let key = name.to_ascii_lowercase();
                        if seen.insert(key) {
                            let short: String = cmd
                                .description
                                .lines()
                                .next()
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .take(100)
                                .collect();
                            if short.is_empty() {
                                lines.push(format!("• /skill:{name}  (or /{name})"));
                            } else {
                                lines.push(format!("• /skill:{name} — {short}"));
                            }
                        }
                    }
                }
                let msg = if lines.is_empty() {
                    "No skills installed yet. Open the Skills Marketplace (⌘⇧M) or add skills under ~/.omp/agent/skills/.".to_string()
                } else {
                    format!(
                        "Available skills ({}):\n{}\nInvoke with `/skill:<name> [prompt]`, `/skill <name> [prompt]`, or `/<name> [prompt]`.",
                        lines.len(),
                        lines.join("\n")
                    )
                };
                if let Some(sess) = &self.session {
                    sess.push_notice(msg, false);
                    self.poll_session(cx);
                    self.jump_to_latest(cx);
                }
            }
            LocalSlashAction::ShowBashHelp => {
                self.overlay = ActiveOverlay::None;
                let msg = "Direct bash commands in TermEmu GUI:\n• `!git status` — runs in your workspace and includes output in the next agent prompt\n• `!!ls -la` — runs in your workspace without adding output to agent context\n• `/bash <cmd>` or `/sh <cmd>` — same as `!<cmd>`";
                if let Some(sess) = &self.session {
                    sess.push_notice(msg, false);
                    self.poll_session(cx);
                    self.jump_to_latest(cx);
                }
            }
            LocalSlashAction::OpenModel => {
                self.overlay = if self.overlay == ActiveOverlay::ModelAndProvider {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::ModelAndProvider
                };
            }
            LocalSlashAction::OpenContext => {
                self.overlay = if self.overlay == ActiveOverlay::ContextBreakdown {
                    ActiveOverlay::None
                } else {
                    ActiveOverlay::ContextBreakdown
                };
            }
            LocalSlashAction::ToggleTasks => {
                if !self.snapshot.plan.is_empty() {
                    self.overlay = if self.overlay == ActiveOverlay::TodoPane {
                        ActiveOverlay::None
                    } else {
                        ActiveOverlay::TodoPane
                    };
                }
            }
            LocalSlashAction::OpenDiff => {
                self.open_diff_review(None, false, cx);
                return;
            }
            LocalSlashAction::Handoff(maybe_agent) => {
                if let Some(target_agent) = maybe_agent {
                    self.emit_handoff_to_agent(target_agent, cx);
                } else {
                    self.overlay = if self.overlay == ActiveOverlay::HandoffPicker {
                        ActiveOverlay::None
                    } else {
                        ActiveOverlay::HandoffPicker
                    };
                }
            }
            LocalSlashAction::OpenBrowser { url, pip } => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::OpenBrowser { url, pip });
            }
            LocalSlashAction::OpenSecretsVault => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::OpenSecretsVault);
            }
            LocalSlashAction::OpenMemory => {
                self.overlay = ActiveOverlay::None;
                cx.emit(AgentPaneEvent::OpenMemory);
            }
            LocalSlashAction::Btw { prompt } => {
                self.overlay = ActiveOverlay::None;
                let (forked_context, forked_turns) =
                    build_forked_context_from_snapshot(&self.snapshot, &self.cwd);
                let title = match prompt.as_deref() {
                    Some(p) if !p.trim().is_empty() => {
                        let short: String = p.trim().chars().take(28).collect();
                        format!("BTW · {short}")
                    }
                    _ => "BTW · Forked Thread".to_string(),
                };
                cx.emit(AgentPaneEvent::SpawnBtwThread {
                    agent: self.agent_kind,
                    cwd: self.cwd.clone(),
                    title,
                    forked_context,
                    forked_turns,
                    initial_prompt: prompt,
                });
            }
        }
        cx.notify();
    }

    fn open_diff_review(
        &mut self,
        focus_path: Option<String>,
        agent_review: bool,
        cx: &mut Context<Self>,
    ) {
        let repo_root = git_repo_root(&self.cwd).unwrap_or_else(|| self.cwd.clone());
        let use_agent = agent_review
            || (self.git_dirty_count == 0 && !self.snapshot.checkpoints.reviews.is_empty());
        self.overlay = ActiveOverlay::None;
        cx.emit(AgentPaneEvent::OpenDiffReview {
            repo_root,
            focus_path,
            agent_review: use_agent,
            agent_pane_id: self.pane_id,
        });
        cx.notify();
    }

    fn emit_handoff_to_agent(&mut self, target_agent: AgentKind, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        let brief = build_handoff_brief(&self.snapshot, &self.cwd);
        let base_title = self
            .snapshot
            .session_title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Handoff");
        let title = format!("{} · {}", target_agent.short_name(), base_title);
        cx.emit(AgentPaneEvent::SpawnHandoffThread {
            target_agent,
            cwd: self.cwd.clone(),
            title,
            draft_prompt: brief,
        });
        cx.notify();
    }

    fn restart_session(&mut self, cx: &mut Context<Self>) {
        let (binary_override, servers) =
            collect_effective_mcp_servers(self.agent_kind, &self.cwd, cx);
        let policy = self.current_sandbox_policy(cx);
        self.inspecting_worker_id = None;
        self.inspecting_bg_job_id = None;
        self.overlay = ActiveOverlay::None;
        self.pending_policy_restart = false;
        self.stream_reveal_bytes.clear();
        if let Some(sess) = &self.session
            && sess.agent_kind() == self.agent_kind
            && sess.sandbox_policy() == &policy
        {
            sess.reset_with_workspace(self.cwd.clone(), servers);
            self.poll_session(cx);
            cx.notify();
            return;
        }

        self.session = None;
        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), self.pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        env_extra.extend(isolation_env_vars());
        match AgentSession::start(
            self.agent_kind,
            self.cwd.clone(),
            None,
            false,
            binary_override.as_deref(),
            servers.clone(),
            env_extra,
            policy,
        ) {
            Ok(sess) => {
                self.start_error = None;
                self.attach_session_wakeup(&sess);
                self.snapshot = sess.snapshot();
                self.last_revision = self.snapshot.revision;
                self.reset_transcript_caches();
                self.session = Some(sess);
            }
            Err(err) => {
                self.start_error = Some(err.to_string());
                let mut snap =
                    AgentTranscriptState::new(self.agent_kind, self.cwd.clone(), servers);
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
        let source_dir = self.origin_cwd.clone();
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
                        let (_, servers) =
                            collect_effective_mcp_servers(view.agent_kind, &mount_path, cx);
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
                    layerfs_workspace_commit(&handle, "TermEmu agent checkpoint")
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
        let Some((handle, project, branch, dest_dir)) = self.layerfs_workspace.as_ref().map(|w| {
            (
                w.handle.clone(),
                w.project.clone(),
                w.branch.clone(),
                w.source_dir.clone(),
            )
        }) else {
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    layerfs_publish_and_export(&handle, &project, &branch, &dest_dir)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match res {
                    Ok((c, applied)) => {
                        view.layerfs_feedback = Some((
                            format!("Published & exported {applied} file(s) to host ({c})"),
                            false,
                        ));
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
        let Some((handle, project)) = self
            .layerfs_workspace
            .as_ref()
            .map(|w| (w.handle.clone(), w.project.clone()))
        else {
            return;
        };
        self.layerfs_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { layerfs_workspace_cleanup(&handle, Some(&project)) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.layerfs_busy = false;
                match res {
                    Ok(()) => {
                        view.layerfs_workspace = None;
                        let restore_cwd = view.origin_cwd.clone();
                        view.cwd = restore_cwd.clone();
                        let (_, servers) =
                            collect_effective_mcp_servers(view.agent_kind, &restore_cwd, cx);
                        if let Some(sess) = &view.session {
                            sess.reset_with_workspace(restore_cwd, servers);
                        }
                        view.layerfs_feedback = Some((
                            "Unmounted LayerFS workspace & restored host folder".into(),
                            false,
                        ));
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

    fn has_secondary_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.transcript_search_input.read(cx).focus_handle(cx).is_focused(window)
            || self.model_search_input.read(cx).focus_handle(cx).is_focused(window)
            || self.history_search_input.read(cx).focus_handle(cx).is_focused(window)
            || self.mcp_name_input.read(cx).focus_handle(cx).is_focused(window)
            || self.mcp_target_input.read(cx).focus_handle(cx).is_focused(window)
            || self.plan_edit_input.read(cx).focus_handle(cx).is_focused(window)
            || self.plan_revise_input.read(cx).focus_handle(cx).is_focused(window)
            || self.plan_save_path_input.read(cx).focus_handle(cx).is_focused(window)
            || self
                .elicitation_text_inputs
                .values()
                .any(|inp| inp.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Focuses the composer and inserts a printable character when keyboard input arrives
    /// while the pane (or shell) is focused outside the composer textarea (for example after
    /// clicking the transcript, dismissing an overlay, or switching tabs).
    /// Returns `true` if the keystroke was consumed.
    pub(crate) fn try_type_into_composer(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay != ActiveOverlay::None
            || self.lightbox_image.is_some()
            || self.inspecting_worker_id.is_some()
            || self.inspecting_bg_job_id.is_some()
            || self.has_secondary_input_focused(window, cx)
        {
            return false;
        }
        let mods = &ev.keystroke.modifiers;
        if mods.platform || mods.control {
            return false;
        }
        if let Some(ch) = ev.keystroke.key_char.as_deref()
            && !ch.is_empty()
            && !ch.chars().all(|c| c.is_control())
        {
            crate::browser_pane::ensure_gpui_first_responder(window, true);
            let fh = self.composer.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            let text = ch.to_string();
            self.composer.update(cx, |st, cx| {
                st.insert(text, window, cx);
            });
            cx.notify();
            return true;
        }
        if ev.keystroke.key == "backspace" && !mods.alt && !mods.shift {
            crate::browser_pane::ensure_gpui_first_responder(window, true);
            let fh = self.composer.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
            return true;
        }
        false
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
            if self.transcript_search_open {
                self.transcript_search_open = false;
                self.transcript_search_matches.clear();
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.confirm_restore_turn.is_some() {
                self.confirm_restore_turn = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.lightbox_image.is_some() {
                self.lightbox_image = None;
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.overlay != ActiveOverlay::None {
                self.overlay = ActiveOverlay::None;
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.inspecting_worker_id.is_some() || self.inspecting_bg_job_id.is_some() {
                self.inspecting_worker_id = None;
                self.inspecting_bg_job_id = None;
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.plan_card_mode != PlanCardMode::Preview
                && self.active_pending_plan_review().is_some()
            {
                self.plan_card_mode = PlanCardMode::Preview;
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
        if self.overlay == ActiveOverlay::SessionHistory {
            let k = ev.keystroke.key.as_str();
            let filtered = self.filtered_history_sessions(cx);
            if k == "down" && !filtered.is_empty() {
                let next = (self.history_selected_idx + 1).min(filtered.len() - 1);
                self.history_selected_idx = next;
                self.history_scroll.scroll_to_item(next);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if k == "up" && !filtered.is_empty() {
                let next = self.history_selected_idx.saturating_sub(1);
                self.history_selected_idx = next;
                self.history_scroll.scroll_to_item(next);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if k == "enter"
                && !ev.keystroke.modifiers.shift
                && !ev.keystroke.modifiers.control
                && !ev.keystroke.modifiers.platform
            {
                if let Some(sel) = filtered.get(self.history_selected_idx).cloned() {
                    self.resume_history_session(sel, cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        if !self.composer.read(cx).focus_handle(cx).is_focused(window) {
            if self.has_secondary_input_focused(window, cx) {
                return;
            }
            if self.inspecting_worker_id.is_some() || self.inspecting_bg_job_id.is_some() {
                let k = ev.keystroke.key.as_str();
                if k == "[" || (k == "left" && ev.keystroke.modifiers.alt) {
                    self.step_inspected_task(-1, cx);
                    cx.stop_propagation();
                    return;
                }
                if k == "]" || (k == "right" && ev.keystroke.modifiers.alt) {
                    self.step_inspected_task(1, cx);
                    cx.stop_propagation();
                    return;
                }
            }
            if ev.keystroke.key == "v"
                && ev.keystroke.modifiers.platform
                && !ev.keystroke.modifiers.control
                && !ev.keystroke.modifiers.alt
                && let Some(item) = cx.read_from_clipboard()
                && self.handle_composer_paste(&item, window, cx)
            {
                cx.stop_propagation();
                return;
            }
            if self.try_type_into_composer(ev, window, cx) {
                cx.stop_propagation();
            }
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
        if ev.keystroke.key == "down"
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
            && let Some(cur_idx) = self.history_cursor
        {
            if cur_idx + 1 < self.prompt_history.len() {
                let next_idx = cur_idx + 1;
                if let Some(next_val) = self.prompt_history.get(next_idx).cloned() {
                    self.history_cursor = Some(next_idx);
                    self.composer.update(cx, |st, cx| {
                        st.set_value(next_val, window, cx);
                    });
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            } else {
                self.history_cursor = None;
                self.composer.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        if ev.keystroke.key == "tab"
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
        {
            let cur_val = self.composer.read(cx).value().to_string();
            let query = self.slash_cycle_query.as_deref().unwrap_or(&cur_val);
            let matches = matching_slash_commands(
                query,
                &self.snapshot.slash_commands,
                &self.installed_skills,
            );
            if !matches.is_empty() {
                self.handle_composer_slash_tab(ev.keystroke.modifiers.shift, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if ev.keystroke.key == "enter"
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
        {
            // Plain Enter queues while busy (second Enter promotes immediately);
            // Cmd+Enter / Opt+Enter sends straight away as mid-turn steering.
            let send_immediately =
                ev.keystroke.modifiers.platform || ev.keystroke.modifiers.alt;
            self.submit_composer(send_immediately, window, cx);
            cx.stop_propagation();
        }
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
        let top_pad_px = content_top_clearance(&settings);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .pt(px(top_pad_px))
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
                    .child(self.render_composer_dock(tokens, true, window, cx))
                    .when_some(self.render_hero_recent_sessions(tokens, cx), |el, recent| {
                        el.child(recent)
                    }),
            )
            .into_any_element()
    }

    fn render_hero_recent_sessions(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ws_matches: Vec<OmpSessionSummary> = self
            .history_sessions
            .iter()
            .filter(|s| s.matches_workspace(&self.cwd))
            .take(4)
            .cloned()
            .collect();
        let (rows, showing_all) = if !ws_matches.is_empty() {
            (ws_matches, false)
        } else {
            let fallback: Vec<OmpSessionSummary> =
                self.history_sessions.iter().take(4).cloned().collect();
            (fallback, true)
        };
        if rows.is_empty() {
            return None;
        }
        let now_ms = now_unix_ms();
        let hover_bg = tokens.hover_bg;
        let is_dark = tokens.is_dark;
        let card_bg = translucent_theme_surface(tokens, 0.035, 0.60);
        let border_c = tokens.border_subtle;
        let hdr_text = if is_dark {
            Hsla::white().opacity(0.84)
        } else {
            tokens.text_muted
        };

        Some(
            div()
                .w_full()
                .pt(px(6.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(hdr_text)
                                .child(Icon::new(IconName::Clock).size(px(11.5)))
                                .child(if showing_all {
                                    "Recent sessions"
                                } else {
                                    "Recent in this workspace"
                                }),
                        )
                        .child(
                            div()
                                .id("hero-history-view-all")
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(hdr_text)
                                .hover(move |s| s.text_color(tokens.text))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_history_overlay(window, cx);
                                }))
                                .child("View all (⇧⌘H)"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .rounded(px(11.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_c)
                        .p(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(rows.into_iter().map(|summary| {
                            let sid = summary.session_id.clone();
                            let title = summary.display_title();
                            let rel = format_relative_time(summary.updated_at_ms, now_ms);
                            let turns = if summary.user_turns == 1 {
                                "1 turn".to_string()
                            } else {
                                format!("{} turns", summary.user_turns)
                            };
                            let ws_lbl = showing_all.then(|| summary.workspace_label());
                            let click_summary = summary.clone();
                            div()
                                .id(SharedString::from(format!("hero-hist-{sid}")))
                                .w_full()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resume_history_session(click_summary.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .text_color(tokens.text.opacity(0.92))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(10.8))
                                        .text_color(tokens.text_muted)
                                        .when_some(ws_lbl, |d, ws| d.child(ws))
                                        .child(turns)
                                        .child(rel),
                                )
                        })),
                )
                .into_any_element(),
        )
    }

    // ── Virtualized Editorial Transcript (`ListState::measure_all` + Minimal Splice + Per-Row Fingerprints) ───

    fn compute_row_fingerprint(&self, spec: &TranscriptRowSpec, fold_finished: bool) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::mem::discriminant(spec).hash(&mut h);
        let hash_item = |item: &AgentTranscriptItem, h: &mut std::collections::hash_map::DefaultHasher| {
            std::mem::discriminant(item).hash(h);
            match item {
                AgentTranscriptItem::User { id, text, images, .. } => {
                    id.hash(h);
                    text.len().hash(h);
                    images.len().hash(h);
                }
                AgentTranscriptItem::Assistant { id, text } => {
                    id.hash(h);
                    text.len().hash(h);
                    self.visible_stream_text(id, text).0.len().hash(h);
                    self.rich_ui.item_ui_hash(id).hash(h);
                }
                AgentTranscriptItem::Thinking { id, text, collapsed } => {
                    id.hash(h);
                    text.len().hash(h);
                    self.visible_stream_text(id, text).0.len().hash(h);
                    collapsed.hash(h);
                }
                AgentTranscriptItem::Tool(tc) => {
                    tc.call_id.hash(h);
                    std::mem::discriminant(&tc.status).hash(h);
                    tc.expanded.hash(h);
                    tc.title.len().hash(h);
                    tc.input_json.len().hash(h);
                    tc.output_text.len().hash(h);
                    tc.terminal_output.len().hash(h);
                    tc.diff.is_some().hash(h);
                    tc.extra_diffs.len().hash(h);
                    tc.sources.len().hash(h);
                    tc.exit_code.hash(h);
                    self.rich_ui.item_ui_hash(&tc.call_id).hash(h);
                    if tc.category == AgentToolCategory::Subagent {
                        let mut matching_workers = 0usize;
                        for w in &self.snapshot.subagents {
                            if w.parent_call_id == tc.call_id {
                                matching_workers += 1;
                                w.id.hash(h);
                                std::mem::discriminant(&w.status).hash(h);
                            }
                        }
                        matching_workers.hash(h);
                    }
                }
                AgentTranscriptItem::Permission(p) => {
                    p.id.hash(h);
                    p.resolved.is_some().hash(h);
                }
                AgentTranscriptItem::Elicitation(e) => {
                    e.id.hash(h);
                    e.resolved.is_some().hash(h);
                    self.elicitation_answers
                        .get(&e.id)
                        .map(HashMap::len)
                        .hash(h);
                    self.elicitation_validation_error
                        .get(&e.id)
                        .map(String::len)
                        .hash(h);
                    if e.plan_review.is_some() {
                        (self.plan_card_mode as u8).hash(h);
                    }
                }
                AgentTranscriptItem::Notice { id, text, is_error } => {
                    id.hash(h);
                    text.len().hash(h);
                    is_error.hash(h);
                }
                AgentTranscriptItem::Compaction {
                    id,
                    tokens_before,
                    tokens_after,
                    error,
                } => {
                    id.hash(h);
                    tokens_before.hash(h);
                    tokens_after.hash(h);
                    error.as_ref().map(String::len).hash(h);
                }
                AgentTranscriptItem::Irc {
                    id,
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } => {
                    id.hash(h);
                    std::mem::discriminant(direction).hash(h);
                    from.hash(h);
                    to.hash(h);
                    body.len().hash(h);
                    status.hash(h);
                    self.rich_ui.item_ui_hash(id).hash(h);
                }
            }
        };

        match spec {
            TranscriptRowSpec::BottomPad => {}
            TranscriptRowSpec::Item { item_idx, turn_idx } => {
                item_idx.hash(&mut h);
                turn_idx.hash(&mut h);
                if let Some(item) = self.snapshot.items.get(*item_idx) {
                    hash_item(item, &mut h);
                }
            }
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx,
                end_idx,
                is_finished,
                turn_idx,
            } => {
                start_idx.hash(&mut h);
                end_idx.hash(&mut h);
                is_finished.hash(&mut h);
                turn_idx.hash(&mut h);
                if let Some(run) = self.snapshot.items.get(*start_idx..*end_idx) {
                    let group_key = match run.first() {
                        Some(AgentTranscriptItem::Thinking { id, .. }) => format!("wg-{id}"),
                        Some(AgentTranscriptItem::Tool(tc)) => format!("wg-{}", tc.call_id),
                        _ => format!("wg-{start_idx}"),
                    };
                    let default_open = !(*is_finished && fold_finished);
                    let is_open = if default_open {
                        !self.collapsed_work_groups.contains(&group_key)
                    } else {
                        self.expanded_work_groups.contains(&group_key)
                    };
                    is_open.hash(&mut h);
                    if is_open {
                        for it in run {
                            hash_item(it, &mut h);
                        }
                    } else {
                        for it in run {
                            if let AgentTranscriptItem::Tool(tc) = it {
                                std::mem::discriminant(&tc.status).hash(&mut h);
                                tc.duration_ms.hash(&mut h);
                            }
                        }
                    }
                }
            }
            TranscriptRowSpec::GroupedReads {
                start_idx,
                end_idx,
                turn_idx,
            } => {
                start_idx.hash(&mut h);
                end_idx.hash(&mut h);
                turn_idx.hash(&mut h);
                if let Some(run) = self.snapshot.items.get(*start_idx..*end_idx) {
                    let group_key = match run.first() {
                        Some(AgentTranscriptItem::Tool(tc)) => format!("rg-{}", tc.call_id),
                        _ => format!("rg-{start_idx}"),
                    };
                    let expanded = self.expanded_read_groups.contains(&group_key);
                    expanded.hash(&mut h);
                    if expanded {
                        for it in run {
                            hash_item(it, &mut h);
                        }
                    }
                }
            }
        }
        h.finish()
    }

    fn sync_transcript_rows(&mut self, cx: &mut Context<Self>) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let style_sig = (
            settings.agent_chat_style as u8,
            settings.agent_density as u8,
            (settings.agent_font_size * 10.0).round() as u16,
            settings.agent_transcript_width as u8,
        );
        let sig = (
            settings.agent_fold_work,
            settings.agent_fold_finished_work,
            settings.agent_group_file_reads,
            self.snapshot.status.is_busy(),
            style_sig.0,
            style_sig.1,
            style_sig.2,
            style_sig.3,
        );
        let session_changed = self.last_rows_session_id.is_some()
            && self.last_rows_session_id != self.snapshot.session_id
            && !self.render_rows.is_empty();
        if !session_changed
            && self.cached_rows_revision == self.snapshot.revision
            && self.cached_rows_settings_sig == sig
            && self.cached_rows_toggle_gen == self.work_group_toggle_gen
            && self.cached_rows_stream_gen == self.stream_reveal_gen
            && self.cached_rows_rich_gen == self.rich_ui_gen
            && !self.rich_ui.has_running_scripts()
            && !self.render_rows.is_empty()
        {
            return;
        }

        let prev_style_sig = (
            self.cached_rows_settings_sig.4,
            self.cached_rows_settings_sig.5,
            self.cached_rows_settings_sig.6,
            self.cached_rows_settings_sig.7,
        );
        let style_changed = !self.render_rows.is_empty() && prev_style_sig != style_sig;

        let (new_rows, new_user_map) = build_transcript_row_specs(
            &self.snapshot.items,
            sig.0,
            sig.2,
            sig.3,
        );
        let new_fps: Vec<u64> = new_rows
            .iter()
            .map(|spec| self.compute_row_fingerprint(spec, sig.1))
            .collect();

        let old_len = self.render_rows.len();
        let new_len = new_rows.len();
        let list_len = self.transcript_list_state.item_count();

        if session_changed || old_len == 0 || new_len == 0 || list_len != old_len {
            self.render_rows = new_rows;
            self.render_row_fingerprints = new_fps;
            self.user_turn_row_indices = new_user_map;
            self.last_rows_session_id = self.snapshot.session_id.clone();
            self.cached_rows_revision = self.snapshot.revision;
            self.cached_rows_settings_sig = sig;
            self.cached_rows_toggle_gen = self.work_group_toggle_gen;
            self.cached_rows_stream_gen = self.stream_reveal_gen;
            self.cached_rows_rich_gen = self.rich_ui_gen;
            if session_changed || new_len == 0 {
                self.rich_ui.clear_render_caches();
            }
            self.transcript_list_state.reset(new_len);
            self.transcript_list_state.set_follow_mode(FollowMode::Tail);
            self.transcript_list_state.scroll_to_end();
        } else {
            let plan = plan_transcript_row_diff(&self.render_rows, &new_rows);
            let old_end = old_len - plan.suffix;
            let new_end = new_len - plan.suffix;

            let old_fps = std::mem::replace(&mut self.render_row_fingerprints, new_fps);
            self.render_rows = new_rows;
            self.user_turn_row_indices = new_user_map;
            self.last_rows_session_id = self.snapshot.session_id.clone();
            self.cached_rows_revision = self.snapshot.revision;
            self.cached_rows_settings_sig = sig;
            self.cached_rows_toggle_gen = self.work_group_toggle_gen;
            self.cached_rows_stream_gen = self.stream_reveal_gen;
            self.cached_rows_rich_gen = self.rich_ui_gen;

            if let Some((old_range, new_count)) = plan.splice {
                self.transcript_list_state.splice(old_range, new_count);
            }
            for range in plan.remeasure_ranges {
                self.transcript_list_state.remeasure_items(range);
            }

            if style_changed {
                self.transcript_list_state.remeasure();
            } else {
                // Remeasure ONLY surviving rows whose content/expanded fingerprint changed.
                let remeasure_run = |indices: Vec<usize>| {
                    let mut i = 0;
                    while i < indices.len() {
                        let start = indices[i];
                        let mut end = start + 1;
                        while i + 1 < indices.len() && indices[i + 1] == end {
                            i += 1;
                            end += 1;
                        }
                        self.transcript_list_state.remeasure_items(start..end);
                        i += 1;
                    }
                };
                let mut changed_indices = Vec::new();
                for i in 0..plan.prefix {
                    if old_fps.get(i) != self.render_row_fingerprints.get(i) {
                        changed_indices.push(i);
                    }
                }
                for k in 0..plan.suffix {
                    let old_i = old_end + k;
                    let new_i = new_end + k;
                    if old_fps.get(old_i) != self.render_row_fingerprints.get(new_i) {
                        changed_indices.push(new_i);
                    }
                }
                if !changed_indices.is_empty() {
                    remeasure_run(changed_indices);
                }
            }
        }

        if self.transcript_search_open {
            self.recompute_transcript_search_matches(cx);
        }
    }

    fn render_transcript_row(
        &mut self,
        row_idx: usize,
        tokens: &ThemeTokens,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(spec) = self.render_rows.get(row_idx).cloned() else {
            return div().into_any_element();
        };
        let settings = cx.global::<AppThemeState>().settings.clone();
        let col_max_w = settings.agent_transcript_width.max_width_px();
        let item_gap = settings.agent_density.item_gap_px();
        let top_pad_px = if row_idx == 0 {
            content_top_clearance(&settings)
        } else {
            0.0
        };
        if matches!(spec, TranscriptRowSpec::BottomPad) {
            return div().w_full().h(px(16.0)).into_any_element();
        }

        self.rich_ui.begin_row_render(row_idx);

        let chat_style = settings.agent_chat_style;
        let user_bubble_style = settings.agent_user_bubble_style;
        let fold_finished = settings.agent_fold_finished_work;
        let group_reads = settings.agent_group_file_reads;
        let style_is_dark = tokens.is_dark;
        let style_border = tokens.border_subtle;
        let style_surface = if style_is_dark {
            Hsla::white().opacity(0.032)
        } else {
            Hsla::black().opacity(0.025)
        };
        let style_card_surface = translucent_theme_surface(tokens, 0.03, 0.66);
        let style_mono = tokens.ui_mono.clone();
        let style_faint = tokens.text_faint;
        let style_muted = tokens.text_muted;
        let style_accent = tokens.accent;

        let wrap_for_chat_style = move |el: AnyElement,
                                        dot_color: Hsla,
                                        is_user: bool,
                                        role_tag: &'static str,
                                        turn_num: usize|
              -> AnyElement {
            match chat_style {
                AgentChatStyle::Reader => el,
                AgentChatStyle::Spine => div()
                    .relative()
                    .pl(px(22.0))
                    .pb(px(4.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(6.5))
                            .top_0()
                            .bottom_0()
                            .w(px(1.5))
                            .bg(style_border.opacity(0.85)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(3.0))
                            .top(px(if is_user { 12.0 } else { 7.0 }))
                            .w(px(8.5))
                            .h(px(8.5))
                            .rounded_full()
                            .bg(dot_color)
                            .border_1()
                            .border_color(if style_is_dark {
                                rgb_hex(0x0D1014)
                            } else {
                                Hsla::white()
                            }),
                    )
                    .child(el)
                    .into_any_element(),
                AgentChatStyle::Console => div()
                    .w_full()
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(style_border.opacity(0.45))
                    .font_family(style_mono.clone())
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .pt(px(if is_user { 9.0 } else { 3.0 }))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_user { style_accent } else { dot_color })
                            .child(if is_user { "❯" } else { "▸" }),
                    )
                    .child(div().flex_1().min_w_0().child(el))
                    .into_any_element(),
                AgentChatStyle::Messenger => {
                    if is_user {
                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(div().w_full().max_w(px(620.0)).child(el))
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(9.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .mt(px(4.0))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_full()
                                    .bg(dot_color.opacity(0.18))
                                    .border_1()
                                    .border_color(dot_color.opacity(0.45))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(style_mono.clone())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(dot_color)
                                    .child(role_tag.chars().next().unwrap_or('A').to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(13.0))
                                    .py(px(10.0))
                                    .rounded(px(13.0))
                                    .bg(style_card_surface)
                                    .border_1()
                                    .border_color(style_border)
                                    .child(el),
                            )
                            .into_any_element()
                    }
                }
                AgentChatStyle::Studio => div()
                    .w_full()
                    .rounded(px(10.0))
                    .bg(style_card_surface)
                    .border_1()
                    .border_color(if is_user {
                        style_accent.opacity(0.32)
                    } else {
                        style_border
                    })
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded_t(px(9.0))
                            .bg(style_surface)
                            .border_b_1()
                            .border_color(style_border.opacity(0.75))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
                                    .child(
                                        div()
                                            .font_family(style_mono.clone())
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(style_muted)
                                            .child(role_tag),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(style_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(style_faint)
                                    .child(format!("#{}", turn_num + 1)),
                            ),
                    )
                    .child(div().px(px(13.0)).py(px(10.0)).child(el))
                    .into_any_element(),
                AgentChatStyle::SplitColumn => div()
                    .w_full()
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(style_border.opacity(0.4))
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w(px(84.0))
                            .flex_shrink_0()
                            .pt(px(if is_user { 8.0 } else { 3.0 }))
                            .pr(px(10.0))
                            .border_r_1()
                            .border_color(style_border.opacity(0.7))
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .font_family(style_mono.clone())
                                    .text_size(px(9.8))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(dot_color)
                                    .child(role_tag),
                            )
                            .child(
                                div()
                                    .font_family(style_mono.clone())
                                    .text_size(px(9.0))
                                    .text_color(style_faint)
                                    .child(format!("turn {}", turn_num + 1)),
                            ),
                    )
                    .child(div().flex_1().min_w_0().child(el))
                    .into_any_element(),
                AgentChatStyle::Notebook => {
                    let cell_label = if is_user {
                        format!("In [{}]:", turn_num + 1)
                    } else if role_tag == "AGENT" {
                        format!("Out[{}]:", turn_num + 1)
                    } else {
                        format!("[{}]", role_tag.to_ascii_lowercase())
                    };
                    div()
                        .w_full()
                        .flex()
                        .items_stretch()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(64.0))
                                .flex_shrink_0()
                                .pt(px(8.0))
                                .font_family(style_mono.clone())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_user { style_accent } else { dot_color })
                                .flex()
                                .justify_end()
                                .child(cell_label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .rounded(px(5.0))
                                .bg(if is_user {
                                    style_surface
                                } else {
                                    style_card_surface
                                })
                                .border_1()
                                .border_color(style_border)
                                .flex()
                                .items_stretch()
                                .child(
                                    div()
                                        .w(px(3.0))
                                        .flex_shrink_0()
                                        .rounded_l(px(4.0))
                                        .bg(dot_color.opacity(0.85)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .child(el),
                                ),
                        )
                        .into_any_element()
                }
                AgentChatStyle::Zen => div()
                    .w_full()
                    .py(px(if is_user { 6.0 } else { 4.0 }))
                    .when(
                        is_user && user_bubble_style != AgentUserBubbleStyle::RightPill,
                        |d| {
                            d.pl(px(12.0))
                                .border_l_2()
                                .border_color(style_accent.opacity(0.45))
                        },
                    )
                    .child(el)
                    .into_any_element(),
            }
        };

        let is_search_hit = self.transcript_search_open
            && self
                .transcript_search_matches
                .get(self.transcript_search_cursor)
                .copied()
                == Some(row_idx);

        let content_el: AnyElement = match spec {
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx,
                end_idx,
                is_finished,
                turn_idx,
            } => {
                if let Some(run) = self.snapshot.items.get(start_idx..end_idx) {
                    let has_running = run.iter().any(|it| {
                        matches!(it, AgentTranscriptItem::Tool(t) if t.status == AgentToolStatus::Running)
                    });
                    let el = self.render_folded_work_group(
                        start_idx,
                        run,
                        is_finished,
                        fold_finished,
                        group_reads,
                        tokens,
                        cx,
                    );
                    let dot = if has_running {
                        rgb_hex(0xE8B968)
                    } else {
                        rgb_hex(0x8AC5BD)
                    };
                    wrap_for_chat_style(el, dot, false, "WORK", turn_idx)
                } else {
                    div().into_any_element()
                }
            }
            TranscriptRowSpec::GroupedReads {
                start_idx,
                end_idx,
                turn_idx,
            } => {
                if let Some(slice) = self.snapshot.items.get(start_idx..end_idx) {
                    let run: Vec<&AgentToolCall> = slice
                        .iter()
                        .filter_map(|it| match it {
                            AgentTranscriptItem::Tool(t) => Some(t),
                            _ => None,
                        })
                        .collect();
                    let el = self.render_grouped_reads(&run, tokens, cx);
                    wrap_for_chat_style(el, rgb_hex(0x8AC5BD), false, "READ", turn_idx)
                } else {
                    div().into_any_element()
                }
            }
            TranscriptRowSpec::Item { item_idx, turn_idx } => {
                let Some(item) = self.snapshot.items.get(item_idx) else {
                    self.rich_ui.end_row_render();
                    return div().into_any_element();
                };
                let is_tail_item = item_idx + 1 == self.snapshot.items.len();
                match item {
                    AgentTranscriptItem::User {
                        id, text, images, ..
                    } => {
                        let el = self.render_user_bubble(id, text, images, turn_idx, tokens, cx);
                        wrap_for_chat_style(el, tokens.accent, true, "YOU", turn_idx)
                    }
                    AgentTranscriptItem::Thinking {
                        id,
                        text,
                        collapsed,
                    } => {
                        let el = self.render_thinking_narrative(
                            id,
                            text,
                            *collapsed,
                            is_tail_item,
                            tokens,
                            cx,
                        );
                        wrap_for_chat_style(el, rgb_hex(0xD4A263), false, "THINK", turn_idx)
                    }
                    AgentTranscriptItem::Assistant { id, text } => {
                        let el = self.render_assistant_editorial(
                            id,
                            text,
                            is_tail_item,
                            tokens,
                            cx,
                        );
                        wrap_for_chat_style(el, rgb_hex(0x5EB878), false, "AGENT", turn_idx)
                    }
                    AgentTranscriptItem::Tool(tc) => {
                        let el = self.render_tool_item(tc, tokens, cx);
                        wrap_for_chat_style(
                            el,
                            tool_category_visual(tc.category).1,
                            false,
                            "TOOL",
                            turn_idx,
                        )
                    }
                    AgentTranscriptItem::Permission(p) => {
                        let el = self.render_permission_callout(p, tokens, cx);
                        wrap_for_chat_style(el, rgb_hex(0xEAB308), false, "PERM", turn_idx)
                    }
                    AgentTranscriptItem::Elicitation(e) => {
                        let el = self.render_elicitation_callout(e, tokens, cx);
                        wrap_for_chat_style(el, rgb_hex(0x60A5FA), false, "ASK", turn_idx)
                    }
                    AgentTranscriptItem::Compaction {
                        id,
                        tokens_before,
                        tokens_after,
                        error,
                    } => self.render_compaction_divider(
                        id,
                        *tokens_before,
                        *tokens_after,
                        error.as_deref(),
                        tokens,
                    ),
                    AgentTranscriptItem::Notice { id, text, is_error } => {
                        let el = self.render_notice_pill(id, text, *is_error, tokens, cx);
                        wrap_for_chat_style(
                            el,
                            if *is_error {
                                rgb_hex(0xF27983)
                            } else {
                                tokens.text_faint
                            },
                            false,
                            "NOTE",
                            turn_idx,
                        )
                    }
                    AgentTranscriptItem::Irc {
                        id,
                        direction,
                        from,
                        to,
                        body,
                        status,
                        ..
                    } => {
                        let dot = match direction {
                            AgentIrcDirection::PushbackToAgent => rgb_hex(0xE8B968),
                            AgentIrcDirection::PushForwardToMain => rgb_hex(0x5EB878),
                        };
                        let el = self.render_irc_relay_block(
                            id,
                            *direction,
                            from,
                            to,
                            body,
                            status.as_deref(),
                            tokens,
                            cx,
                        );
                        wrap_for_chat_style(el, dot, false, "IRC", turn_idx)
                    }
                }
            }
            TranscriptRowSpec::BottomPad => unreachable!(),
        };

        self.rich_ui.end_row_render();

        div()
            .w_full()
            .px(px(24.0))
            .pt(px(top_pad_px))
            .pb(px(item_gap))
            .child(
                div()
                    .w_full()
                    .when_some(col_max_w, |d, mw| d.max_w(px(mw)))
                    .mx_auto()
                    .when(is_search_hit, |d| {
                        d.rounded(px(8.0))
                            .bg(tokens.accent.opacity(0.08))
                            .border_1()
                            .border_color(tokens.accent.opacity(0.45))
                            .px(px(6.0))
                            .py(px(3.0))
                    })
                    .child(content_el),
            )
            .into_any_element()
    }

    fn render_transcript(
        &mut self,
        tokens: &ThemeTokens,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_transcript_rows(cx);

        let settings = cx.global::<AppThemeState>().settings.clone();
        let show_rail = settings.agent_show_prompt_rail;
        let top_pad_px = content_top_clearance(&settings);
        let user_turns = &self.cached_user_turns;
        let user_positions = &self.cached_user_positions;
        let total_turns = user_turns.len();
        let active_turn = self
            .active_rail_turn
            .unwrap_or_else(|| total_turns.saturating_sub(1));
        let rail_indices: Vec<usize> = if show_rail && !user_turns.is_empty() {
            sample_prompt_rail_indices(total_turns, active_turn, 40)
        } else {
            Vec::new()
        };

        let entity = cx.entity();
        let tokens_for_rows = tokens.clone();
        let list_el = list(
            self.transcript_list_state.clone(),
            move |row_idx, window, app| {
                entity.update(app, |this, cx| {
                    this.render_transcript_row(row_idx, &tokens_for_rows, window, cx)
                })
            },
        )
        .size_full()
        .min_h_0();

        let is_scrolled_up = self.transcript_list_state.max_offset_for_scrollbar().y > px(0.0)
            && !self.transcript_list_state.is_following_tail()
            && !self.transcript_list_state.is_scrolled_to_end().unwrap_or(false);
        let jump_pill = is_scrolled_up.then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(12.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("agent-jump-latest-pill")
                        .cursor_pointer()
                        .px(px(11.0))
                        .py(px(5.0))
                        .rounded_full()
                        .bg(translucent_theme_surface(tokens, 0.04, 0.94))
                        .border_1()
                        .border_color(tokens.border_strong)
                        .shadow(popover_shadows(tokens.is_dark))
                        .hover(|s| s.border_color(tokens.accent.opacity(0.65)))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.jump_to_latest(cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            Icon::new(IconName::ArrowDown)
                                .size(px(11.5))
                                .text_color(tokens.accent),
                        )
                        .child("Jump to latest"),
                )
        });

        let scroller = div()
            .id(("agent-transcript-viewport", self.pane_id.0.as_u128() as usize))
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(list_el)
            .vertical_scrollbar(&self.transcript_list_state)
            .when_some(jump_pill, |el, pill| el.child(pill));

        let search_bar = self.transcript_search_open.then(|| {
            let total = self.transcript_search_matches.len();
            let count_lbl = if total == 0 {
                "0 / 0".to_string()
            } else {
                format!("{} / {total}", self.transcript_search_cursor + 1)
            };
            div()
                .id("agent-transcript-search")
                .absolute()
                .top(px(top_pad_px + 8.0))
                .right(px(28.0))
                .w(px(300.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(10.0))
                .bg(translucent_theme_surface(tokens, 0.04, 0.92))
                .border_1()
                .border_color(tokens.border_strong)
                .shadow(popover_shadows(tokens.is_dark))
                .flex()
                .items_center()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Icon::new(IconName::Search)
                        .size(px(12.0))
                        .text_color(tokens.text_faint),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.transcript_search_input).appearance(false).xsmall()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child(count_lbl),
                )
                .child(
                    Button::new("agent-search-prev")
                        .icon(IconName::ChevronUp)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_transcript_search(-1, cx);
                        })),
                )
                .child(
                    Button::new("agent-search-next")
                        .icon(IconName::ChevronDown)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_transcript_search(1, cx);
                        })),
                )
                .child(
                    Button::new("agent-search-close")
                        .icon(IconName::X)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.transcript_search_open = false;
                            this.transcript_search_matches.clear();
                            this.composer.read(cx).focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })),
                )
        });

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.has_secondary_input_focused(window, cx) {
                        this.focus_handle.focus(window, cx);
                    }
                }),
            )
            .child(scroller)
            .when_some(search_bar, |el, bar| el.child(bar))
            // Positional Right-Edge User-Message Sidebar (scrolls cleanly via MessageScrollerState)
            .when(show_rail && !rail_indices.is_empty(), |el| {
                let is_dark = tokens.is_dark;
                el.child(
                    div()
                        .absolute()
                        .right(px(4.0))
                        .top(px(top_pad_px + 6.0))
                        .bottom(px(20.0))
                        .w(px(22.0))
                        .children(rail_indices.into_iter().map(|ti| {
                            let snippet = user_turns
                                .get(ti)
                                .map(|(_, s)| s.as_str())
                                .unwrap_or("");
                            let pos_frac = user_positions.get(ti).copied().unwrap_or(0.05);
                            let is_active = ti == active_turn;
                            let tick_w = if is_active { 14.0 } else { 9.0 };
                            let maybe_row_idx = self.user_turn_row_indices.get(&ti).copied();
                            let bar_c = if is_active {
                                rgb_hex(0xE8B968)
                            } else if is_dark {
                                Hsla::white().opacity(0.48)
                            } else {
                                Hsla::black().opacity(0.42)
                            };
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
                                    this.active_rail_turn = Some(ti);
                                    if let Some(r_idx) = maybe_row_idx {
                                        this.transcript_list_state.scroll_to(ListOffset {
                                            item_ix: r_idx,
                                            offset_in_item: px(0.0),
                                        });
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
        let _ = tool_count;
        let extra_steps = run.len().saturating_sub(icons.len());
        let semantic = summarize_work_group(run);
        let heading = if has_running {
            format!("Working · {semantic}")
        } else if total_ms >= 300 {
            format!("{semantic} · {}", format_duration_ms(total_ms))
        } else {
            semantic
        };

        let key_click = group_key.clone();
        let total_items = self.snapshot.items.len();
        let revealed_body = is_open.then(|| {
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
                        inner_steps.push(self.render_grouped_reads(&reads, tokens, cx));
                    } else if let Some(single) = reads.first() {
                        inner_steps.push(self.render_tool_item(single, tokens, cx));
                    }
                    continue;
                }
                match &run[i] {
                    AgentTranscriptItem::Thinking { id, text, collapsed } => {
                        let is_tail_item = start_idx + i + 1 == total_items;
                        inner_steps.push(self.render_thinking_narrative(
                            id,
                            text,
                            *collapsed,
                            is_tail_item,
                            tokens,
                            cx,
                        ));
                    }
                    AgentTranscriptItem::Tool(tc) => {
                        inner_steps.push(self.render_tool_item(tc, tokens, cx));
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
        });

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
                        this.work_group_toggle_gen = this.work_group_toggle_gen.wrapping_add(1);
                        cx.notify();
                    }))
                    .when(has_running, |el| el.child(render_working_ring(self.anim_phase, 12.0, tokens)))
                    .child(if has_running {
                        ShimmerText::new(heading)
                            .duration(Duration::from_millis(1800))
                            .highlight_color(tokens.accent)
                            .font_weight(FontWeight::MEDIUM)
                            .into_any_element()
                    } else {
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(heading)
                            .into_any_element()
                    })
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

        let action = if is_open { "Close tasks" } else { "Tasks" };
        let tooltip = format!("{action} ({completed}/{total}) · {preview_label}");

        div()
            .id("composer-todo-trigger")
            .flex_shrink_0()
            .h(px(22.0))
            .px(px(6.5))
            .rounded_full()
            .when(is_open, |el| el.bg(hover_bg))
            .when(!is_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(5.0))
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
                11.0,
                1.8,
                done_col,
                done_col.opacity(0.24),
            ))
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if all_done {
                        done_col
                    } else {
                        tokens.text_muted
                    })
                    .child(format!("{completed}/{total}")),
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

    fn resolve_skill_doc_path(&self, skill_name: &str, hinted_path: Option<&str>) -> Option<PathBuf> {
        if let Some(raw) = hinted_path.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(raw);
            if p.is_file() {
                return Some(p);
            }
            for candidate in [p.join("SKILL.md"), p.join("skill.md")] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        let matched = self.installed_skills.iter().find(|s| {
            s.skill_id.eq_ignore_ascii_case(skill_name) || s.name.eq_ignore_ascii_case(skill_name)
        })?;
        for candidate in [
            matched.path.join("SKILL.md"),
            matched.path.join("skill.md"),
            matched.path.clone(),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn render_user_message_body(
        &self,
        id: &str,
        text: &str,
        tokens: &ThemeTokens,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if text.trim().is_empty() {
            return None;
        }
        if let Some(inv) = parse_skill_invocation_message(text) {
            let is_dark = tokens.is_dark;
            let skill_ink = if is_dark {
                rgb_hex(0x6EE7B7)
            } else {
                rgb_hex(0x047857)
            };
            let pill_bg = if is_dark {
                rgb_hex(0x6EE7B7).opacity(0.13)
            } else {
                rgb_hex(0x10B981).opacity(0.12)
            };
            let pill_hover_bg = if is_dark {
                rgb_hex(0x6EE7B7).opacity(0.22)
            } else {
                rgb_hex(0x10B981).opacity(0.20)
            };
            let pill_border = if is_dark {
                rgb_hex(0x6EE7B7).opacity(0.30)
            } else {
                rgb_hex(0x059669).opacity(0.34)
            };
            let doc_path = self.resolve_skill_doc_path(&inv.name, inv.path.as_deref());
            let tip = if doc_path.is_some() {
                format!("Skill: {} · Click to inspect SKILL.md", inv.name)
            } else {
                format!("Skill: {}", inv.name)
            };
            let pill_label = format!("/{}", inv.name);
            let pill = div()
                .id(SharedString::from(format!("u-skill-{id}")))
                .px(px(8.0))
                .py(px(2.5))
                .rounded(px(6.5))
                .bg(pill_bg)
                .border_1()
                .border_color(pill_border)
                .flex()
                .items_center()
                .gap(px(5.0))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when_some(doc_path, |el, open_path| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(pill_hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(AgentPaneEvent::OpenFile {
                                path: open_path.clone(),
                            });
                            cx.stop_propagation();
                        }))
                })
                .child(
                    Icon::new(IconName::Sparkles)
                        .size(px(11.0))
                        .text_color(skill_ink),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(skill_ink)
                        .child(pill_label),
                )
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(skill_ink.opacity(0.72))
                        .child("Skill"),
                );

            let has_prefix = !inv.prefix_context.trim().is_empty();
            let has_prompt = !inv.user_prompt.trim().is_empty();
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(has_prefix, |d| {
                        d.child(
                            SelectableText::new(
                                SharedString::from(format!("u-pre-{id}")),
                                inv.prefix_context.clone(),
                            )
                            .in_paint_order(),
                        )
                    })
                    .child(div().flex().flex_wrap().items_center().gap(px(6.0)).child(pill))
                    .when(has_prompt, |d| {
                        d.child(
                            SelectableText::new(
                                SharedString::from(format!("u-txt-{id}")),
                                inv.user_prompt.clone(),
                            )
                            .in_paint_order(),
                        )
                    })
                    .into_any_element(),
            );
        }

        Some(
            SelectableText::new(
                SharedString::from(format!("u-txt-{id}")),
                text.to_string(),
            )
            .in_paint_order()
            .into_any_element(),
        )
    }

    fn render_user_bubble(
        &self,
        id: &str,
        text: &str,
        images: &[AgentImageAttachment],
        turn_idx: usize,
        tokens: &ThemeTokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        let turn_num = turn_idx + 1;
        let has_checkpoint = self.snapshot.checkpoints.has_checkpoint_for_turn(turn_num);
        let settings = &cx.global::<AppThemeState>().settings;
        let font_sz = settings.agent_font_size;
        let line_h = font_sz * 1.48;
        let style = settings.agent_user_bubble_style;
        let bg = translucent_theme_surface(tokens, 0.08, 0.62);
        let border = mix_hsla(tokens.border_subtle, tokens.accent, 0.22);
        let body_el = self.render_user_message_body(id, text, tokens, cx);

        let images_strip = (!images.is_empty()).then(|| {
            let align_end = style == AgentUserBubbleStyle::RightPill;
            div()
                .flex()
                .flex_wrap()
                .when(align_end, |d| d.justify_end())
                .gap(px(6.0))
                .children(images.iter().filter_map(|att| {
                    let preview = self.transcript_image_cache.get(&att.id).cloned()?;
                    let name = att.name.clone();
                    let tip = format!("{} · {}", att.name, format_byte_size(att.byte_len()));
                    let preview_click = preview.clone();
                    let name_click = name.clone();
                    Some(
                        div()
                            .id(SharedString::from(format!("u-img-{}", att.id)))
                            .cursor_pointer()
                            .w(px(112.0))
                            .h(px(80.0))
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .hover(|s| s.border_color(rgb_hex(0x8AC5BD).opacity(0.65)))
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.lightbox_image =
                                    Some((name_click.clone(), preview_click.clone()));
                                cx.notify();
                            }))
                            .child(
                                img(preview)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                }))
        });

        let bubble = match style {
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
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .text_size(px(font_sz))
                        .line_height(px(line_h))
                        .text_color(tokens.text)
                        .when_some(images_strip, |d, strip| d.child(strip))
                        .when_some(body_el, |d, body| d.child(body)),
                )
                .into_any_element(),
            AgentUserBubbleStyle::EditorialLeft => div()
                .id(SharedString::from(format!("u-{id}")))
                .mt(px(6.0))
                .w_full()
                .px(px(13.0))
                .py(px(8.5))
                .rounded(px(10.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex()
                .flex_col()
                .gap(px(7.0))
                .text_size(px(font_sz))
                .line_height(px(line_h))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .when_some(images_strip, |d, strip| d.child(strip))
                .when_some(body_el, |d, body| d.child(body))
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
                        .text_color(tokens.accent),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .when_some(images_strip, |d, strip| d.child(strip))
                        .when_some(body_el, |d, body| d.child(body)),
                )
                .into_any_element(),
        };

        if !has_checkpoint {
            return bubble;
        }
        let align_right = style == AgentUserBubbleStyle::RightPill;
        let is_dark = tokens.is_dark;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(bubble)
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(align_right, |d| d.justify_end())
                    .child(
                        div()
                            .id(SharedString::from(format!("u-restore-{id}")))
                            .cursor_pointer()
                            .px(px(6.5))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .hover(move |s| {
                                s.bg(if is_dark {
                                    Hsla::white().opacity(0.07)
                                } else {
                                    Hsla::black().opacity(0.05)
                                })
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.0))
                            .text_color(tokens.text_faint)
                            .tooltip(|w, cx| {
                                Tooltip::new("Restore files to checkpoint before this turn")
                                    .build(w, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_restore_turn = Some(turn_num);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::RotateCcw).size(px(10.0)))
                            .child("Restore checkpoint"),
                    ),
            )
            .into_any_element()
    }

    /// Reference Screenshot 11.19.21 & 11.33.18 PM warm italic `Thought` / `Thinking…` narrative,
    /// honoring `agent_fold_thinking` and `agent_thought_lines` with zero scroll-yank on toggle!
    fn render_thinking_narrative(
        &self,
        id: &str,
        text: &str,
        collapsed: bool,
        is_tail_item: bool,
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
        let use_stream_fade =
            !truncated && (is_catching_up || (self.snapshot.status.is_busy() && is_tail_item));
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
                    .child(if use_stream_fade && !effectively_folded {
                        ShimmerText::new(header_label)
                            .duration(Duration::from_millis(1800))
                            .highlight_color(rgb_hex(0xD4A263))
                            .into_any_element()
                    } else {
                        div().child(header_label).into_any_element()
                    })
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
                        TextView::new(
                            &self
                                .rich_ui
                                .cached_text_view(&format!("think-md-{id}"), &preview, cx),
                        )
                        .selectable(true)
                        .stream_fade(use_stream_fade),
                    ),
            )
            .into_any_element()
    }

    fn render_assistant_editorial(
        &self,
        id: &str,
        text: &str,
        is_tail_item: bool,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_sz = cx.global::<AppThemeState>().settings.agent_font_size;
        let copy_key = format!("asst-{id}");
        let copied = self.is_copied(&copy_key);
        let text_for_copy = text.to_string();
        let (visible_text, is_catching_up) = self.visible_stream_text(id, text);
        let use_stream_fade =
            is_catching_up || (self.snapshot.status.is_busy() && is_tail_item);

        div()
            .id(SharedString::from(format!("asst-{id}")))
            .py(px(2.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(render_rich_markdown_body(
                self,
                id,
                visible_text,
                use_stream_fade,
                font_sz,
                tokens,
                cx,
            ))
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
                        )
                        .child({
                            let quote_id = id.to_string();
                            let quote_text = text.trim().chars().take(600).collect::<String>();
                            let is_dark = tokens.is_dark;
                            div()
                                .id(SharedString::from(format!("asst-quote-{id}")))
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .hover(move |s| {
                                    s.bg(if is_dark {
                                        Hsla::white().opacity(0.06)
                                    } else {
                                        Hsla::black().opacity(0.05)
                                    })
                                })
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.quoted_excerpts.push(QuotedExcerpt {
                                        id: format!("q-{}-{}", quote_id, this.quoted_excerpts.len()),
                                        text: quote_text.clone(),
                                    });
                                    this.composer.read(cx).focus_handle(cx).focus(window, cx);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Quote).size(px(10.5)))
                                .child("Quote")
                        }),
                )
            })
            .into_any_element()
    }

    /// Reference Screenshot 11.18.57 PM compact collapsed cluster (`⚙ 📄 +N`) expanding into clickable file rows.
    fn render_grouped_reads(
        &self,
        calls: &[&AgentToolCall],
        tokens: &ThemeTokens,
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

        let revealed_paths = expanded.then(|| {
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
        });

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
                        this.work_group_toggle_gen = this.work_group_toggle_gen.wrapping_add(1);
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tc.category {
            AgentToolCategory::Shell => self.render_shell_block(tc, tokens, cx),
            AgentToolCategory::Edit if tc.diff.is_some() => {
                self.render_diff_card(tc, tokens, cx)
            }
            AgentToolCategory::Subagent => self.render_subagent_inline_row(tc, tokens, cx),
            AgentToolCategory::Mcp => self.render_mcp_tool_row(tc, tokens, cx),
            AgentToolCategory::Web => self.render_web_tool_row(tc, tokens, cx),
            _ => self.render_borderless_tool_row(tc, tokens, cx),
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
        let detailed_cards =
            cx.global::<AppThemeState>().settings.agent_tool_display == AgentToolDisplay::DetailedCards;
        let command_preview = extract_command_preview(&tc.input_json, &tc.title);
        let is_script_tool = matches!(
            tc.language.as_deref(),
            Some("python") | Some("javascript") | Some("typescript")
        ) || matches!(
            tc.name.to_ascii_lowercase().as_str(),
            "python" | "python3" | "eval"
        ) || command_preview.lines().count() >= 3;
        let show_card = tc.status == AgentToolStatus::Running
            || tc.status == AgentToolStatus::Failed
            || tc.expanded
            || detailed_cards
            || is_script_tool;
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

        render_tool_script_card(self, tc, &command_preview, tokens, cx)
    }

    fn render_diff_card(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(diff) = tc.diff.as_ref() else {
            return self.render_borderless_tool_row(tc, tokens, cx);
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
                            .child({
                                let pane_rel = self.relative_display_path(&diff.path);
                                div()
                                    .id(SharedString::from(format!("diff-pane-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(Hsla::white().opacity(0.08)))
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_muted)
                                    .tooltip(|w, cx| {
                                        Tooltip::new("Open in Git Diff pane").build(w, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_diff_review(Some(pane_rel.clone()), false, cx);
                                    }))
                                    .child("Diff Pane")
                            })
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
                (style != AgentDiffViewStyle::Compact || tc.expanded)
                    .then(|| render_inline_diff_body(diff, style, tc.expanded, tokens)),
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
        let completed = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Completed)
            .count();
        let failed = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Failed)
            .count();
        let emerald = if tokens.is_dark {
            rgb_hex(0x22C55E)
        } else {
            rgb_hex(0x16A34A)
        };
        let fail_red = rgb_hex(0xF27983);
        let all_done = running == 0 && !workers.is_empty() && failed == 0;
        let has_failed = running == 0 && failed > 0;

        div()
            .id(SharedString::from(format!("sub-inline-{}", tc.call_id)))
            .cursor_pointer()
            .py(px(2.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(if has_failed {
                fail_red
            } else {
                tokens.text_muted
            })
            .hover(|s| s.text_color(tokens.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(wid) = &first_wid {
                    this.inspecting_worker_id = Some(wid.clone());
                    cx.notify();
                }
            }))
            .when(running > 0, |el| {
                el.child(render_working_ring(self.anim_phase, 11.5, tokens))
            })
            .when(all_done, |el| {
                el.child(
                    Icon::new(IconName::Check)
                        .size(px(11.5))
                        .text_color(emerald),
                )
            })
            .when(has_failed, |el| {
                el.child(
                    Icon::new(IconName::CircleX)
                        .size(px(11.5))
                        .text_color(fail_red),
                )
            })
            .when(!workers.is_empty(), |el| {
                el.child(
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
            })
            .child(if workers.is_empty() {
                tc.title.clone()
            } else if running > 0 {
                format!("{running}/{} Agents running", workers.len())
            } else if failed == 0 {
                format!(
                    "{} Agent{} completed",
                    workers.len(),
                    if workers.len() == 1 { "" } else { "s" }
                )
            } else {
                format!("{completed} done · {failed} failed")
            })
            .when(all_done, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(emerald.opacity(0.18))
                        .border_1()
                        .border_color(emerald.opacity(0.42))
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(emerald)
                        .child("Done"),
                )
            })
            .child(Icon::new(IconName::ChevronRight).size(px(11.0)))
            .into_any_element()
    }

    fn render_mcp_tool_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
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
                                render_working_ring(self.anim_phase, 12.0, tokens)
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
                tc.expanded
                    .then(|| self.render_tool_io_drawer(tc, tokens, cx)),
                |el, body| el.child(body),
            )
            .into_any_element()
    }

    fn render_web_tool_row(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = self.render_borderless_tool_row(tc, tokens, cx);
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
                                render_working_ring(self.anim_phase, 12.0, tokens)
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
                tc.expanded
                    .then(|| self.render_tool_io_drawer(tc, tokens, cx)),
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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                        let in_lines: Vec<&str> = pretty_input.lines().collect();
                        let in_total = in_lines.len();
                        let in_key = format!("io-in-{}", tc.call_id);
                        let in_collapsed = self.rich_ui.is_output_collapsed(&in_key, in_total > 6);
                        let in_text = if in_collapsed && in_total > 6 {
                            in_lines[..6].join("\n")
                        } else {
                            pretty_input.clone()
                        };
                        let in_key_click = in_key.clone();
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text_faint)
                                                .child("ARGUMENTS"),
                                        )
                                        .when(in_total > 6, |r| {
                                            r.child(
                                                div()
                                                    .id(SharedString::from(format!("io-in-tog-{}", tc.call_id)))
                                                    .cursor_pointer()
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.accent)
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.rich_ui_mut()
                                                            .toggle_output_collapsed(in_key_click.clone(), true);
                                                        cx.notify();
                                                    }))
                                                    .child(if in_collapsed {
                                                        format!("Show all {in_total} lines")
                                                    } else {
                                                        "Collapse".to_string()
                                                    }),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("io-in-{}", tc.call_id)))
                                        .overflow_hidden()
                                        .text_color(tokens.text_muted)
                                        .child(
                                            SelectableText::new(
                                                SharedString::from(format!(
                                                    "io-in-txt-{}",
                                                    tc.call_id
                                                )),
                                                in_text,
                                            )
                                            .in_paint_order(),
                                        ),
                                ),
                        )
                    })
                    .when(!output_clip.trim().is_empty(), |el| {
                        let out_lines: Vec<&str> = output_clip.lines().collect();
                        let out_total = out_lines.len();
                        let out_key = format!("io-out-{}", tc.call_id);
                        let out_collapsed = self.rich_ui.is_output_collapsed(&out_key, out_total > 8);
                        let out_text = if out_collapsed && out_total > 8 {
                            out_lines[..8].join("\n")
                        } else {
                            output_clip.clone()
                        };
                        let out_key_click = out_key.clone();
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text_faint)
                                                .child("RESULT"),
                                        )
                                        .when(out_total > 8, |r| {
                                            r.child(
                                                div()
                                                    .id(SharedString::from(format!("io-out-tog-{}", tc.call_id)))
                                                    .cursor_pointer()
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.accent)
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.rich_ui_mut()
                                                            .toggle_output_collapsed(out_key_click.clone(), true);
                                                        cx.notify();
                                                    }))
                                                    .child(if out_collapsed {
                                                        format!("Show all {out_total} lines")
                                                    } else {
                                                        "Collapse".to_string()
                                                    }),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("io-out-{}", tc.call_id)))
                                        .overflow_hidden()
                                        .text_color(tokens.text)
                                        .child(
                                            SelectableText::new(
                                                SharedString::from(format!(
                                                    "io-out-txt-{}",
                                                    tc.call_id
                                                )),
                                                out_text,
                                            )
                                            .in_paint_order(),
                                        ),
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
                            .flex_1()
                            .min_w_0()
                            .font_family("Menlo")
                            .text_size(px(12.0))
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!("perm-sum-{}", p.id)),
                                    p.summary.clone(),
                                )
                                .in_paint_order(),
                            ),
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

    fn active_pending_plan_review(&self) -> Option<(String, AgentPlanReviewMeta)> {
        self.snapshot.items.iter().find_map(|item| {
            let AgentTranscriptItem::Elicitation(e) = item else {
                return None;
            };
            if e.resolved.is_some() {
                return None;
            }
            let meta = e.plan_review.clone()?;
            Some((e.id.clone(), meta))
        })
    }

    fn default_plan_display_path(&self, title: &str) -> String {
        let abs = default_plan_save_path(&self.cwd, title);
        abs.strip_prefix(&self.cwd)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| abs.display().to_string())
    }

    fn ensure_plan_card_seeded(
        &mut self,
        prompt_id: &str,
        meta: &AgentPlanReviewMeta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plan_active_id.as_deref() == Some(prompt_id) {
            return;
        }
        self.plan_active_id = Some(prompt_id.to_string());
        self.plan_card_mode = PlanCardMode::Preview;
        self.plan_edit_dirty = false;
        self.plan_saved_notice = None;
        self.plan_last_saved_path = None;
        self.plan_edit_seeding = true;
        let content = meta.content.clone();
        self.plan_edit_input.update(cx, |st, cx| {
            st.set_value(content, window, cx);
        });
        self.plan_edit_seeding = false;
        self.plan_revise_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        let suggested = meta
            .plan_path
            .as_deref()
            .and_then(|raw| resolve_plan_disk_path(&self.cwd, raw))
            .map(|abs| {
                abs.strip_prefix(&self.cwd)
                    .map(|rel| rel.display().to_string())
                    .unwrap_or_else(|_| abs.display().to_string())
            })
            .unwrap_or_else(|| self.default_plan_display_path(&meta.title));
        self.plan_save_path_input.update(cx, |st, cx| {
            st.set_value(suggested, window, cx);
        });
    }

    fn reset_plan_card_after_resolve(&mut self) {
        self.plan_active_id = None;
        self.plan_card_mode = PlanCardMode::Preview;
        self.plan_edit_dirty = false;
        self.plan_saved_notice = None;
        self.plan_last_saved_path = None;
    }

    fn submit_active_plan_revise(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((prompt_id, meta)) = self.active_pending_plan_review() else {
            return;
        };
        let note = self.plan_revise_input.read(cx).value().trim().to_string();
        let has_edits =
            self.plan_active_id.as_deref() == Some(prompt_id.as_str()) && self.plan_edit_dirty;
        let edited_content = has_edits.then(|| self.plan_edit_input.read(cx).value().to_string());

        let follow_up = if let Some(edited) = edited_content {
            let save_target = meta
                .plan_path
                .as_deref()
                .and_then(|raw| resolve_plan_disk_path(&self.cwd, raw));
            let saved_res = save_plan_markdown(
                &self.cwd,
                &meta.title,
                &edited,
                save_target.as_ref().and_then(|p| p.to_str()),
            );
            let target_hint = match saved_res {
                Ok(path) => format!("Updated plan saved at `{}`.", path.display()),
                Err(_) => "Updated plan content follows.".to_string(),
            };
            if note.is_empty() {
                format!(
                    "{target_hint} Please update the active plan to match these edits and request approval again:\n\n{edited}"
                )
            } else {
                format!(
                    "{target_hint} Please apply the requested revisions to the edited plan and request approval again.\n\nRevision notes:\n{note}\n\nEdited plan:\n{edited}"
                )
            }
        } else if !note.is_empty() {
            format!(
                "Please revise the plan before implementing and request approval again:\n\n{note}"
            )
        } else {
            String::new()
        };

        let label = match (has_edits, !note.is_empty()) {
            (true, true) => "Edited & revised",
            (true, false) => "Edited · re-proposing",
            (false, true) => "Revision requested",
            (false, false) => "Refine plan",
        };
        if let Some(sess) = &self.session {
            sess.respond_plan_review(
                &prompt_id,
                &meta.field_key,
                &meta.refine_option,
                label,
                (!follow_up.is_empty()).then_some(follow_up.as_str()),
            );
            self.reset_plan_card_after_resolve();
            self.plan_revise_input
                .update(cx, |st, cx| st.set_value("", window, cx));
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn submit_active_plan_apply_edit(&mut self, cx: &mut Context<Self>) {
        let Some((prompt_id, meta)) = self.active_pending_plan_review() else {
            return;
        };
        let edited = self.plan_edit_input.read(cx).value().to_string();
        let save_target = meta
            .plan_path
            .as_deref()
            .and_then(|raw| resolve_plan_disk_path(&self.cwd, raw));
        let target_hint = match save_plan_markdown(
            &self.cwd,
            &meta.title,
            &edited,
            save_target.as_ref().and_then(|p| p.to_str()),
        ) {
            Ok(path) => format!(
                "I edited the plan (saved to `{}`).",
                path.strip_prefix(&self.cwd)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| path.display().to_string())
            ),
            Err(err) => {
                self.plan_saved_notice = Some((format!("Could not write plan: {err}"), true));
                cx.notify();
                return;
            }
        };
        let follow_up = format!(
            "{target_hint} Please update the active plan file to match this exact markdown and re-submit for approval before executing:\n\n{edited}"
        );
        if let Some(sess) = &self.session {
            sess.respond_plan_review(
                &prompt_id,
                &meta.field_key,
                &meta.refine_option,
                "Edited · re-proposing",
                Some(&follow_up),
            );
            self.reset_plan_card_after_resolve();
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn submit_active_plan_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((prompt_id, meta)) = self.active_pending_plan_review() else {
            return;
        };
        let custom_path = self.plan_save_path_input.read(cx).value().trim().to_string();
        let content = if self.plan_active_id.as_deref() == Some(prompt_id.as_str())
            && self.plan_edit_dirty
        {
            self.plan_edit_input.read(cx).value().to_string()
        } else {
            meta.content.clone()
        };
        match save_plan_markdown(
            &self.cwd,
            &meta.title,
            &content,
            (!custom_path.is_empty()).then_some(custom_path.as_str()),
        ) {
            Ok(saved) => {
                let display = saved
                    .strip_prefix(&self.cwd)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| saved.display().to_string());
                self.plan_saved_notice = Some((format!("Saved to {display}"), false));
                self.plan_last_saved_path = Some(saved);
            }
            Err(err) => {
                self.plan_saved_notice = Some((format!("Save failed: {err}"), true));
                self.plan_last_saved_path = None;
            }
        }
        cx.notify();
    }

    fn render_plan_review_card(
        &self,
        e: &AgentElicitationPrompt,
        meta: &AgentPlanReviewMeta,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let resolved_disk = meta
            .plan_path
            .as_deref()
            .and_then(|raw| resolve_plan_disk_path(&self.cwd, raw))
            .filter(|p| p.is_file());
        let path_label = meta.plan_path.as_deref().map(|raw| {
            resolve_plan_disk_path(&self.cwd, raw)
                .and_then(|abs| abs.strip_prefix(&self.cwd).ok().map(|r| r.display().to_string()))
                .unwrap_or_else(|| raw.to_string())
        });

        let accent_bg = tokens.accent.opacity(if is_dark { 0.16 } else { 0.12 });
        let chip_bg = if is_dark {
            Hsla::white().opacity(0.06)
        } else {
            Hsla::black().opacity(0.05)
        };
        let border_subtle = if is_dark {
            Hsla::white().opacity(0.09)
        } else {
            Hsla::black().opacity(0.10)
        };
        let ok_col = if is_dark {
            rgb_hex(0x67DF9F)
        } else {
            rgb_hex(0x16A34A)
        };
        let err_col = if is_dark {
            rgb_hex(0xF87171)
        } else {
            rgb_hex(0xDC2626)
        };

        // Compact resolved card inside the scrollable transcript.
        if let Some(res_label) = &e.resolved {
            let open_path = resolved_disk.clone();
            return div()
                .id(SharedString::from(format!("plan-resolved-{}", e.id)))
                .py(px(5.0))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(7.0))
                .text_size(px(12.2))
                .child(Icon::new(IconName::FileText).size(px(13.0)).text_color(tokens.accent))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(accent_bg)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.accent)
                        .child("PLAN"),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(meta.title.clone()),
                )
                .when_some(path_label, |el, lbl| {
                    if let Some(path) = open_path {
                        el.child(
                            div()
                                .id(SharedString::from(format!("plan-open-res-{}", e.id)))
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(chip_bg)
                                .hover(|s| s.opacity(0.85))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(tokens.text_muted)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(AgentPaneEvent::OpenFile { path: path.clone() });
                                }))
                                .child(lbl)
                                .child(Icon::new(IconName::ExternalLink).size(px(9.5))),
                        )
                    } else {
                        el.child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(chip_bg)
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child(lbl),
                        )
                    }
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(ok_col)
                        .child(format!("· {res_label}")),
                )
                .into_any_element();
        }

        // Unresolved interactive Plan Review Card in the composer-docked approval queue.
        let is_seeded = self.plan_active_id.as_deref() == Some(e.id.as_str());
        let mode = if is_seeded {
            self.plan_card_mode
        } else {
            PlanCardMode::Preview
        };
        let is_dirty = is_seeded && self.plan_edit_dirty;
        let preview_markdown = if is_dirty {
            self.plan_edit_input.read(cx).value().to_string()
        } else {
            meta.content.clone()
        };
        let saved_notice = is_seeded.then(|| self.plan_saved_notice.clone()).flatten();
        let saved_path = is_seeded.then(|| self.plan_last_saved_path.clone()).flatten();

        let prompt_id = e.id.clone();
        let meta_for_approve = meta.clone();
        let meta_for_edit = meta.clone();
        let meta_for_revise = meta.clone();
        let meta_for_save = meta.clone();
        let meta_for_discard = meta.clone();
        let open_disk_path = resolved_disk.clone();
        let font_sz = (cx.global::<AppThemeState>().settings.agent_font_size - 0.5).max(11.5);

        let body_el: AnyElement = match mode {
            PlanCardMode::Preview => div()
                .id(SharedString::from(format!("plan-preview-scroll-{}", e.id)))
                .w_full()
                .max_h(px(260.0))
                .overflow_y_scrollbar()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(if is_dark {
                    Hsla::black().opacity(0.22)
                } else {
                    Hsla::black().opacity(0.03)
                })
                .border_1()
                .border_color(border_subtle)
                .text_size(px(font_sz))
                .line_height(px(font_sz * 1.5))
                .text_color(tokens.text)
                .child({
                    let ctx = self.rich_ui.cached_autolink_context(&self.cwd);
                    let linked = term_core::autolink_agent_markdown(&preview_markdown, &ctx);
                    render_smart_markdown_view(
                        self,
                        SharedString::from(format!("plan-md-{}", e.id)),
                        linked,
                        false,
                        tokens,
                        cx,
                    )
                })
                .into_any_element(),
            PlanCardMode::Edit => div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .w_full()
                        .min_h(px(180.0))
                        .max_h(px(260.0))
                        .overflow_y_scrollbar()
                        .rounded(px(8.0))
                        .bg(if is_dark {
                            Hsla::black().opacity(0.28)
                        } else {
                            cx.theme().background
                        })
                        .border_1()
                        .border_color(tokens.accent.opacity(0.5))
                        .p(px(6.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.8))
                        .child(Textarea::new(&self.plan_edit_input).appearance(false)),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child(format!(
                            "Applying edits saves a copy and sends the updated markdown back so {} refreshes its snapshot before executing.",
                            self.agent_kind.display_name()
                        )),
                )
                .into_any_element(),
            PlanCardMode::Revise => div()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .id(SharedString::from(format!("plan-revise-preview-{}", e.id)))
                        .w_full()
                        .max_h(px(155.0))
                        .overflow_y_scrollbar()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(if is_dark {
                            Hsla::black().opacity(0.20)
                        } else {
                            Hsla::black().opacity(0.03)
                        })
                        .border_1()
                        .border_color(border_subtle)
                        .text_size(px(font_sz))
                        .line_height(px(font_sz * 1.48))
                        .text_color(tokens.text_muted)
                        .child(
                            TextView::new(&self.rich_ui.cached_text_view(
                                &format!("plan-rev-md-{}", e.id),
                                &preview_markdown,
                                cx,
                            ))
                            .selectable(true),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(if is_dark {
                            Hsla::black().opacity(0.28)
                        } else {
                            cx.theme().background
                        })
                        .border_1()
                        .border_color(tokens.accent.opacity(0.45))
                        .child(Input::new(&self.plan_revise_input).appearance(false)),
                )
                .into_any_element(),
            PlanCardMode::Save => div()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .id(SharedString::from(format!("plan-save-preview-{}", e.id)))
                        .w_full()
                        .max_h(px(155.0))
                        .overflow_y_scrollbar()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(if is_dark {
                            Hsla::black().opacity(0.20)
                        } else {
                            Hsla::black().opacity(0.03)
                        })
                        .border_1()
                        .border_color(border_subtle)
                        .text_size(px(font_sz))
                        .line_height(px(font_sz * 1.48))
                        .text_color(tokens.text_muted)
                        .child(
                            TextView::new(&self.rich_ui.cached_text_view(
                                &format!("plan-save-md-{}", e.id),
                                &preview_markdown,
                                cx,
                            ))
                            .selectable(true),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("Path"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(8.0))
                                .py(px(4.5))
                                .rounded(px(7.0))
                                .bg(if is_dark {
                                    Hsla::black().opacity(0.28)
                                } else {
                                    cx.theme().background
                                })
                                .border_1()
                                .border_color(tokens.accent.opacity(0.45))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.5))
                                .child(Input::new(&self.plan_save_path_input).appearance(false)),
                        ),
                )
                .into_any_element(),
        };

        let footer_el: AnyElement = match mode {
            PlanCardMode::Preview => {
                let pid_approve = prompt_id.clone();
                let pid_edit = prompt_id.clone();
                let pid_revise = prompt_id.clone();
                let pid_save = prompt_id.clone();
                let pid_discard = prompt_id.clone();
                let pid_decline = prompt_id.clone();
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .when(!is_dirty, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "plan-approve-{}",
                                        e.id
                                    )))
                                    .icon(IconName::Check)
                                    .label("Approve & execute")
                                    .xsmall()
                                    .primary()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(sess) = &this.session {
                                            sess.respond_plan_review(
                                                &pid_approve,
                                                &meta_for_approve.field_key,
                                                &meta_for_approve.approve_option,
                                                "Approved",
                                                None,
                                            );
                                            this.reset_plan_card_after_resolve();
                                            this.poll_session(cx);
                                        }
                                        cx.notify();
                                    })),
                                )
                            })
                            .when(is_dirty, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "plan-apply-prev-{}",
                                        e.id
                                    )))
                                    .icon(IconName::Check)
                                    .label("Apply edit & re-propose")
                                    .xsmall()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_active_plan_apply_edit(cx);
                                    })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!("plan-revise-{}", e.id)))
                                    .label("Revise")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ensure_plan_card_seeded(
                                            &pid_revise,
                                            &meta_for_revise,
                                            window,
                                            cx,
                                        );
                                        this.plan_card_mode = PlanCardMode::Revise;
                                        this.plan_revise_input
                                            .read(cx)
                                            .focus_handle(cx)
                                            .focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("plan-edit-{}", e.id)))
                                    .icon(IconName::Pencil)
                                    .label("Edit")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ensure_plan_card_seeded(
                                            &pid_edit,
                                            &meta_for_edit,
                                            window,
                                            cx,
                                        );
                                        this.plan_card_mode = PlanCardMode::Edit;
                                        this.plan_edit_input
                                            .read(cx)
                                            .focus_handle(cx)
                                            .focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("plan-save-{}", e.id)))
                                    .icon(IconName::Save)
                                    .label("Save")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ensure_plan_card_seeded(
                                            &pid_save,
                                            &meta_for_save,
                                            window,
                                            cx,
                                        );
                                        this.plan_card_mode = PlanCardMode::Save;
                                        this.plan_save_path_input
                                            .read(cx)
                                            .focus_handle(cx)
                                            .focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when(is_dirty, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "plan-discard-prev-{}",
                                        e.id
                                    )))
                                    .label("Discard edits")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.plan_active_id = None;
                                        this.ensure_plan_card_seeded(
                                            &pid_discard,
                                            &meta_for_discard,
                                            window,
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!("plan-decline-{}", e.id)))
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
                                            this.reset_plan_card_after_resolve();
                                            this.poll_session(cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            PlanCardMode::Edit => {
                let pid_discard = prompt_id.clone();
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Button::new(SharedString::from(format!(
                                    "plan-edit-apply-{}",
                                    e.id
                                )))
                                .icon(IconName::Check)
                                .label("Apply edit & re-propose")
                                .xsmall()
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_active_plan_apply_edit(cx);
                                })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "plan-edit-save-copy-{}",
                                    e.id
                                )))
                                .icon(IconName::Save)
                                .label("Save copy")
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.plan_card_mode = PlanCardMode::Save;
                                    this.plan_save_path_input
                                        .read(cx)
                                        .focus_handle(cx)
                                        .focus(window, cx);
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new(SharedString::from(format!(
                                    "plan-edit-preview-{}",
                                    e.id
                                )))
                                .label("Preview")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.plan_card_mode = PlanCardMode::Preview;
                                    cx.notify();
                                })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "plan-edit-discard-{}",
                                    e.id
                                )))
                                .label("Discard")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.plan_active_id = None;
                                    this.ensure_plan_card_seeded(
                                        &pid_discard,
                                        &meta_for_discard,
                                        window,
                                        cx,
                                    );
                                    cx.notify();
                                })),
                            ),
                    )
                    .into_any_element()
            }
            PlanCardMode::Revise => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    Button::new(SharedString::from(format!("plan-revise-send-{}", e.id)))
                        .icon(IconName::RotateCcw)
                        .label("Send revision")
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_active_plan_revise(window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("plan-revise-back-{}", e.id)))
                        .label("Back")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.plan_card_mode = PlanCardMode::Preview;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            PlanCardMode::Save => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    Button::new(SharedString::from(format!("plan-save-confirm-{}", e.id)))
                        .icon(IconName::Save)
                        .label("Write file")
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_active_plan_save(window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("plan-save-back-{}", e.id)))
                        .label("Back")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.plan_card_mode = PlanCardMode::Preview;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        };

        div()
            .id(SharedString::from(format!("plan-card-{}", e.id)))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(9.0))
            // Header: badge + title + optional path pill / truncation indicator
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(accent_bg)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(Icon::new(IconName::FileText).size(px(10.5)))
                                    .child("PLAN"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(meta.title.clone()),
                            )
                            .when(is_dirty, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(rgb_hex(0xEAB308).opacity(0.18))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb_hex(0xEAB308))
                                        .child("Edited"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(meta.is_truncated_preview && !is_dirty, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("plan-trunc-{}", e.id)))
                                        .px(px(5.5))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(chip_bg)
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .tooltip(|window, cx| {
                                            Tooltip::new(
                                                "ACP truncates plan approval previews to 12 lines when no prior plan write was captured.",
                                            )
                                            .build(window, cx)
                                        })
                                        .child("12-line preview"),
                                )
                            })
                            .when_some(path_label, |el, lbl| {
                                if let Some(path) = open_disk_path {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "plan-open-{}",
                                                e.id
                                            )))
                                            .cursor_pointer()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(chip_bg)
                                            .hover(|s| s.opacity(0.85))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .tooltip(|window, cx| {
                                                Tooltip::new("Open plan file in editor")
                                                    .build(window, cx)
                                            })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(AgentPaneEvent::OpenFile {
                                                    path: path.clone(),
                                                });
                                            }))
                                            .child(lbl)
                                            .child(Icon::new(IconName::ExternalLink).size(px(9.5))),
                                    )
                                } else {
                                    el.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(chip_bg)
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .child(lbl),
                                    )
                                }
                            }),
                    ),
            )
            // Body (preview / edit / revise / save)
            .child(body_el)
            // Save confirmation / error line
            .when_some(saved_notice, |el, (msg, is_err)| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(if is_err {
                            err_col.opacity(0.12)
                        } else {
                            ok_col.opacity(0.12)
                        })
                        .text_size(px(11.0))
                        .text_color(if is_err { err_col } else { ok_col })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(Icon::new(if is_err {
                                    IconName::X
                                } else {
                                    IconName::Check
                                })
                                .size(px(11.5)))
                                .child(msg),
                        )
                        .when_some(saved_path.filter(|_| !is_err), |row, path| {
                            row.child(
                                Button::new(SharedString::from(format!(
                                    "plan-open-saved-{}",
                                    e.id
                                )))
                                .label("Open")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(AgentPaneEvent::OpenFile { path: path.clone() });
                                })),
                            )
                        }),
                )
            })
            // Action bar
            .child(footer_el)
            .into_any_element()
    }

    fn sync_elicitation_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.snapshot.items.iter().find_map(|it| match it {
            AgentTranscriptItem::Elicitation(e)
                if e.resolved.is_none() && e.plan_review.is_none() =>
            {
                Some((e.id.clone(), e.fields.clone()))
            }
            _ => None,
        });
        let Some((pid, fields)) = pending else {
            return;
        };
        let entry = self.elicitation_answers.entry(pid.clone()).or_default();
        for f in &fields {
            entry.entry(f.key.clone()).or_insert_with(|| {
                let selected = if !f.default_values.is_empty() {
                    f.default_values.clone()
                } else {
                    Vec::new()
                };
                ElicitationFieldAnswer {
                    selected,
                    other_enabled: false,
                }
            });
            let needs_input = matches!(
                f.kind,
                AgentElicitationFieldKind::Text | AgentElicitationFieldKind::Number
            ) || f.allow_other;
            if needs_input {
                let key = (pid.clone(), f.key.clone());
                if !self.elicitation_text_inputs.contains_key(&key) {
                    let placeholder = match f.kind {
                        AgentElicitationFieldKind::Number => "Enter a number…",
                        AgentElicitationFieldKind::Text => "Type your answer…",
                        _ => "Enter custom answer…",
                    };
                    let init_val = if matches!(
                        f.kind,
                        AgentElicitationFieldKind::Text | AgentElicitationFieldKind::Number
                    ) {
                        f.default_values.first().cloned().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let input_ent = cx.new(|cx| {
                        let mut st = InputState::new(window, cx).placeholder(placeholder);
                        if !init_val.is_empty() {
                            st.set_value(init_val, window, cx);
                        }
                        st
                    });
                    let pid_sub = pid.clone();
                    let sub = cx.subscribe(&input_ent, move |this, _, ev: &InputEvent, cx| {
                        if matches!(ev, InputEvent::Change) {
                            this.elicitation_validation_error.remove(&pid_sub);
                            cx.notify();
                        }
                    });
                    self.elicitation_text_inputs.insert(key.clone(), input_ent);
                    self.elicitation_input_subs.insert(key, sub);
                }
            }
        }
    }

    fn clear_elicitation_state(&mut self, pid: &str) {
        self.elicitation_answers.remove(pid);
        self.elicitation_validation_error.remove(pid);
        self.elicitation_text_inputs.retain(|(p, _), _| p != pid);
        self.elicitation_input_subs.retain(|(p, _), _| p != pid);
    }

    fn count_answered_fields(&self, pid: &str, fields: &[AgentElicitationField], cx: &App) -> usize {
        let answers = self.elicitation_answers.get(pid);
        fields
            .iter()
            .filter(|f| {
                let ans = answers.and_then(|m| m.get(&f.key));
                match f.kind {
                    AgentElicitationFieldKind::Text | AgentElicitationFieldKind::Number => self
                        .elicitation_text_inputs
                        .get(&(pid.to_string(), f.key.clone()))
                        .is_some_and(|i| !i.read(cx).value().trim().is_empty()),
                    AgentElicitationFieldKind::Boolean
                    | AgentElicitationFieldKind::SingleSelect
                    | AgentElicitationFieldKind::MultiSelect => {
                        let has_sel = ans.is_some_and(|a| !a.selected.is_empty());
                        let has_other = ans.is_some_and(|a| a.other_enabled)
                            && self
                                .elicitation_text_inputs
                                .get(&(pid.to_string(), f.key.clone()))
                                .is_some_and(|i| !i.read(cx).value().trim().is_empty());
                        has_sel || has_other
                    }
                }
            })
            .count()
    }

    fn render_elicitation_callout(
        &self,
        e: &AgentElicitationPrompt,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(meta) = &e.plan_review {
            return self.render_plan_review_card(e, meta, tokens, cx);
        }

        // Resolved Q&A in transcript: crisp 1-line summary pill
        if let Some(resolved_lbl) = &e.resolved {
            let short_q: String = e
                .message
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Question answered")
                .trim()
                .chars()
                .take(72)
                .collect();
            return div()
                .id(SharedString::from(format!("elicit-done-{}", e.id)))
                .w_full()
                .py(px(4.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(translucent_theme_surface(tokens, 0.03, 0.55))
                .border_1()
                .border_color(tokens.border_subtle)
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
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(12.0))
                                .text_color(rgb_hex(0x5EB878)),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(tokens.text_muted)
                                .child(short_q),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb_hex(0x5EB878))
                        .child(resolved_lbl.clone()),
                )
                .into_any_element();
        }

        let prompt_id = e.id.clone();
        let answers_map = self.elicitation_answers.get(&e.id);
        let is_dark = tokens.is_dark;
        let card_surface = if is_dark {
            Hsla::white().opacity(0.035)
        } else {
            Hsla::black().opacity(0.025)
        };
        let opt_bg = if is_dark {
            Hsla::white().opacity(0.04)
        } else {
            Hsla::black().opacity(0.03)
        };
        let opt_hover = tokens.hover_bg;
        let accent = tokens.accent;
        let total_fields = e.fields.len();
        let answered_fields = self.count_answered_fields(&e.id, &e.fields, cx);
        let validation_err = self.elicitation_validation_error.get(&e.id).cloned();

        let mut field_cards: Vec<AnyElement> = Vec::with_capacity(e.fields.len());
        for (idx, field) in e.fields.iter().enumerate() {
            let ans = answers_map.and_then(|m| m.get(&field.key));
            let selected_vals: Vec<String> = ans
                .map(|a| a.selected.clone())
                .unwrap_or_else(|| field.default_values.clone());
            let other_enabled = ans.is_some_and(|a| a.other_enabled);
            let input_entity = self
                .elicitation_text_inputs
                .get(&(e.id.clone(), field.key.clone()))
                .cloned();

            let mut card = div()
                .id(SharedString::from(format!("elicit-field-{}-{}", e.id, field.key)))
                .w_full()
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(card_surface)
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(accent.opacity(0.16))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(accent)
                                        .child(format!("{}", idx + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.2))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .child(field.title.clone()),
                                ),
                        )
                        .when(field.required, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb_hex(0xE8B968))
                                    .child("Required"),
                            )
                        }),
                )
                .when_some(field.description.clone(), |c, desc| {
                    c.child(
                        div()
                            .pl(px(24.0))
                            .text_size(px(11.2))
                            .line_height(px(16.0))
                            .text_color(tokens.text_muted)
                            .child(desc),
                    )
                });

            match field.kind {
                AgentElicitationFieldKind::SingleSelect => {
                    let mut opts_col = div().pl(px(24.0)).flex().flex_col().gap(px(5.0));
                    for opt in &field.options {
                        let is_sel = !other_enabled && selected_vals.contains(&opt.value);
                        let pid = e.id.clone();
                        let fkey = field.key.clone();
                        let val = opt.value.clone();
                        opts_col = opts_col.child(
                            div()
                                .id(SharedString::from(format!(
                                    "elicit-radio-{}-{}-{}",
                                    e.id, field.key, opt.value
                                )))
                                .cursor_pointer()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(7.5))
                                .bg(if is_sel { accent.opacity(0.16) } else { opt_bg })
                                .border_1()
                                .border_color(if is_sel {
                                    accent.opacity(0.65)
                                } else {
                                    tokens.border_subtle
                                })
                                .hover(move |s| s.bg(if is_sel { accent.opacity(0.20) } else { opt_hover }))
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let st = this
                                        .elicitation_answers
                                        .entry(pid.clone())
                                        .or_default()
                                        .entry(fkey.clone())
                                        .or_default();
                                    st.selected = vec![val.clone()];
                                    st.other_enabled = false;
                                    this.elicitation_validation_error.remove(&pid);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .mt(px(2.0))
                                        .w(px(14.0))
                                        .h(px(14.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if is_sel { accent } else { tokens.text_faint })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(is_sel, |d| {
                                            d.child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(accent))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .text_size(px(11.8))
                                                .font_weight(if is_sel {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(tokens.text)
                                                .child(opt.label.clone()),
                                        )
                                        .when_some(opt.description.clone(), |d, odesc| {
                                            d.child(
                                                div()
                                                    .text_size(px(10.8))
                                                    .text_color(tokens.text_muted)
                                                    .child(odesc),
                                            )
                                        }),
                                ),
                        );
                    }
                    if field.allow_other {
                        let pid = e.id.clone();
                        let fkey = field.key.clone();
                        let other_input = input_entity.clone();
                        opts_col = opts_col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "elicit-other-{}-{}",
                                            e.id, field.key
                                        )))
                                        .cursor_pointer()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(7.5))
                                        .bg(if other_enabled { accent.opacity(0.16) } else { opt_bg })
                                        .border_1()
                                        .border_color(if other_enabled {
                                            accent.opacity(0.65)
                                        } else {
                                            tokens.border_subtle
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let st = this
                                                .elicitation_answers
                                                .entry(pid.clone())
                                                .or_default()
                                                .entry(fkey.clone())
                                                .or_default();
                                            st.other_enabled = !st.other_enabled;
                                            if st.other_enabled {
                                                st.selected.clear();
                                                if let Some(inp) = this
                                                    .elicitation_text_inputs
                                                    .get(&(pid.clone(), fkey.clone()))
                                                {
                                                    inp.read(cx).focus_handle(cx).focus(window, cx);
                                                }
                                            }
                                            this.elicitation_validation_error.remove(&pid);
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(if other_enabled {
                                                    accent
                                                } else {
                                                    tokens.text_faint
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(other_enabled, |d| {
                                                    d.child(
                                                        div().w(px(7.0)).h(px(7.0)).rounded_full().bg(accent),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(tokens.text_muted)
                                                .child("Other…"),
                                        ),
                                )
                                .when(other_enabled, |c| {
                                    c.when_some(other_input, |c, inp| {
                                        c.child(div().pl(px(22.0)).child(Input::new(&inp).xsmall()))
                                    })
                                }),
                        );
                    }
                    card = card.child(opts_col);
                }
                AgentElicitationFieldKind::MultiSelect => {
                    let mut opts_col = div().pl(px(24.0)).flex().flex_col().gap(px(5.0));
                    for opt in &field.options {
                        let is_checked = selected_vals.contains(&opt.value);
                        let pid = e.id.clone();
                        let fkey = field.key.clone();
                        let val = opt.value.clone();
                        let defaults = field.default_values.clone();
                        opts_col = opts_col.child(
                            div()
                                .id(SharedString::from(format!(
                                    "elicit-chk-{}-{}-{}",
                                    e.id, field.key, opt.value
                                )))
                                .cursor_pointer()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(7.5))
                                .bg(if is_checked { accent.opacity(0.16) } else { opt_bg })
                                .border_1()
                                .border_color(if is_checked {
                                    accent.opacity(0.65)
                                } else {
                                    tokens.border_subtle
                                })
                                .hover(move |s| s.bg(if is_checked { accent.opacity(0.20) } else { opt_hover }))
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let st = this
                                        .elicitation_answers
                                        .entry(pid.clone())
                                        .or_default()
                                        .entry(fkey.clone())
                                        .or_insert_with(|| ElicitationFieldAnswer {
                                            selected: defaults.clone(),
                                            other_enabled: false,
                                        });
                                    if let Some(pos) = st.selected.iter().position(|x| x == &val) {
                                        st.selected.remove(pos);
                                    } else {
                                        st.selected.push(val.clone());
                                    }
                                    this.elicitation_validation_error.remove(&pid);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .mt(px(2.0))
                                        .w(px(14.0))
                                        .h(px(14.0))
                                        .flex_shrink_0()
                                        .rounded(px(4.0))
                                        .bg(if is_checked { accent } else { Hsla::transparent_black() })
                                        .border_1()
                                        .border_color(if is_checked { accent } else { tokens.text_faint })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(is_checked, |d| {
                                            d.child(
                                                Icon::new(IconName::Check)
                                                    .size(px(10.0))
                                                    .text_color(Hsla::white()),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .text_size(px(11.8))
                                                .font_weight(if is_checked {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(tokens.text)
                                                .child(opt.label.clone()),
                                        )
                                        .when_some(opt.description.clone(), |d, odesc| {
                                            d.child(
                                                div()
                                                    .text_size(px(10.8))
                                                    .text_color(tokens.text_muted)
                                                    .child(odesc),
                                            )
                                        }),
                                ),
                        );
                    }
                    if field.allow_other {
                        let pid = e.id.clone();
                        let fkey = field.key.clone();
                        let other_input = input_entity.clone();
                        opts_col = opts_col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "elicit-chk-other-{}-{}",
                                            e.id, field.key
                                        )))
                                        .cursor_pointer()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(7.5))
                                        .bg(if other_enabled { accent.opacity(0.16) } else { opt_bg })
                                        .border_1()
                                        .border_color(if other_enabled {
                                            accent.opacity(0.65)
                                        } else {
                                            tokens.border_subtle
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let st = this
                                                .elicitation_answers
                                                .entry(pid.clone())
                                                .or_default()
                                                .entry(fkey.clone())
                                                .or_default();
                                            st.other_enabled = !st.other_enabled;
                                            if st.other_enabled
                                                && let Some(inp) = this
                                                    .elicitation_text_inputs
                                                    .get(&(pid.clone(), fkey.clone()))
                                            {
                                                inp.read(cx).focus_handle(cx).focus(window, cx);
                                            }
                                            this.elicitation_validation_error.remove(&pid);
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(4.0))
                                                .bg(if other_enabled {
                                                    accent
                                                } else {
                                                    Hsla::transparent_black()
                                                })
                                                .border_1()
                                                .border_color(if other_enabled {
                                                    accent
                                                } else {
                                                    tokens.text_faint
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(other_enabled, |d| {
                                                    d.child(
                                                        Icon::new(IconName::Check)
                                                            .size(px(10.0))
                                                            .text_color(Hsla::white()),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(tokens.text_muted)
                                                .child("Other…"),
                                        ),
                                )
                                .when(other_enabled, |c| {
                                    c.when_some(other_input, |c, inp| {
                                        c.child(div().pl(px(22.0)).child(Input::new(&inp).xsmall()))
                                    })
                                }),
                        );
                    }
                    card = card.child(opts_col);
                }
                AgentElicitationFieldKind::Boolean => {
                    let cur_bool = selected_vals.first().map(String::as_str);
                    let row = div()
                        .pl(px(24.0))
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .children([("true", "Yes"), ("false", "No")].into_iter().map(|(v, lbl)| {
                            let is_sel = cur_bool == Some(v);
                            let pid = e.id.clone();
                            let fkey = field.key.clone();
                            div()
                                .id(SharedString::from(format!(
                                    "elicit-bool-{}-{}-{}",
                                    e.id, field.key, v
                                )))
                                .cursor_pointer()
                                .px(px(14.0))
                                .py(px(5.5))
                                .rounded(px(7.5))
                                .bg(if is_sel { accent.opacity(0.20) } else { opt_bg })
                                .border_1()
                                .border_color(if is_sel {
                                    accent.opacity(0.65)
                                } else {
                                    tokens.border_subtle
                                })
                                .text_size(px(11.8))
                                .font_weight(if is_sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(tokens.text)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let st = this
                                        .elicitation_answers
                                        .entry(pid.clone())
                                        .or_default()
                                        .entry(fkey.clone())
                                        .or_default();
                                    st.selected = vec![v.to_string()];
                                    this.elicitation_validation_error.remove(&pid);
                                    cx.notify();
                                }))
                                .child(lbl)
                        }));
                    card = card.child(row);
                }
                AgentElicitationFieldKind::Text | AgentElicitationFieldKind::Number => {
                    if let Some(inp) = input_entity {
                        card = card.child(div().pl(px(24.0)).child(Input::new(&inp).small()));
                    }
                }
            }
            field_cards.push(card.into_any_element());
        }

        let pid_accept = prompt_id.clone();
        let fields_clone = e.fields.clone();
        let pid_decline = prompt_id.clone();

        div()
            .id(SharedString::from(format!("elicit-form-{}", e.id)))
            .w_full()
            .min_w_0()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Pinned Form Header
            .child(
                div()
                    .flex_shrink_0()
                    .pb(px(8.0))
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
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::Sparkles)
                                    .size(px(13.5))
                                    .text_color(accent),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Needs your input"),
                            ),
                    )
                    .when(total_fields > 0, |hdr| {
                        hdr.child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(accent.opacity(0.14))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.2))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .child(format!("{answered_fields}/{total_fields} answered")),
                        )
                    }),
            )
            // Scrollable Form Body (Markdown Preamble + Numbered Question Cards)
            .child(
                div()
                    .id(SharedString::from(format!("elicit-body-{}", e.id)))
                    .flex_1()
                    .min_h_0()
                    .max_h(px(370.0))
                    .overflow_y_scrollbar()
                    .pr(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .when(!e.message.trim().is_empty(), |body| {
                        body.child(
                            div()
                                .w_full()
                                .p(px(10.0))
                                .rounded(px(8.0))
                                .bg(card_surface)
                                .border_1()
                                .border_color(tokens.border_subtle.opacity(0.75))
                                .child(render_smart_markdown_view(
                                    self,
                                    SharedString::from(format!("elicit-md-{}", e.id)),
                                    e.message.clone(),
                                    false,
                                    tokens,
                                    cx,
                                )),
                        )
                    })
                    .children(field_cards),
            )
            // Pinned Form Footer (Validation Error + Decline + Submit)
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.0))
                            .text_color(rgb_hex(0xF27983))
                            .when_some(validation_err, |d, err| d.child(err)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Button::new(SharedString::from(format!("elicit-no-{}", e.id)))
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.clear_elicitation_state(&pid_decline);
                                        if let Some(sess) = &this.session {
                                            sess.respond_elicitation(
                                                &pid_decline,
                                                "decline",
                                                None,
                                                "Declined",
                                            );
                                            this.poll_session(cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("elicit-ok-{}", e.id)))
                                    .label("Submit")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let mut obj = Map::new();
                                        let mut summary = Vec::new();
                                        for f in &fields_clone {
                                            let ans = this
                                                .elicitation_answers
                                                .get(&pid_accept)
                                                .and_then(|m| m.get(&f.key));
                                            let text_val = this
                                                .elicitation_text_inputs
                                                .get(&(pid_accept.clone(), f.key.clone()))
                                                .map(|i| i.read(cx).value().trim().to_string())
                                                .unwrap_or_default();

                                            match f.kind {
                                                AgentElicitationFieldKind::MultiSelect => {
                                                    let mut vals: Vec<String> = ans
                                                        .map(|a| a.selected.clone())
                                                        .unwrap_or_else(|| f.default_values.clone());
                                                    if ans.is_some_and(|a| a.other_enabled)
                                                        && !text_val.is_empty()
                                                        && !vals.contains(&text_val)
                                                    {
                                                        vals.push(text_val);
                                                    }
                                                    if f.required && vals.is_empty() {
                                                        this.elicitation_validation_error.insert(
                                                            pid_accept.clone(),
                                                            format!("Please select at least one option for \"{}\".", f.title),
                                                        );
                                                        cx.notify();
                                                        return;
                                                    }
                                                    if !vals.is_empty() {
                                                        summary.push(vals.join(", "));
                                                        obj.insert(
                                                            f.key.clone(),
                                                            Value::Array(
                                                                vals.into_iter().map(Value::String).collect(),
                                                            ),
                                                        );
                                                    }
                                                }
                                                AgentElicitationFieldKind::SingleSelect => {
                                                    let chosen = if ans.is_some_and(|a| a.other_enabled)
                                                        && !text_val.is_empty()
                                                    {
                                                        Some(text_val)
                                                    } else {
                                                        ans.and_then(|a| a.selected.first().cloned())
                                                            .or_else(|| f.default_values.first().cloned())
                                                    };
                                                    let Some(val) = chosen.filter(|s| !s.trim().is_empty()) else {
                                                        if f.required {
                                                            this.elicitation_validation_error.insert(
                                                                pid_accept.clone(),
                                                                format!("Please choose an option for \"{}\".", f.title),
                                                            );
                                                            cx.notify();
                                                            return;
                                                        }
                                                        continue;
                                                    };
                                                    summary.push(val.clone());
                                                    obj.insert(f.key.clone(), Value::String(val));
                                                }
                                                AgentElicitationFieldKind::Boolean => {
                                                    let chosen = ans
                                                        .and_then(|a| a.selected.first().cloned())
                                                        .or_else(|| f.default_values.first().cloned());
                                                    let Some(val) = chosen else {
                                                        if f.required {
                                                            this.elicitation_validation_error.insert(
                                                                pid_accept.clone(),
                                                                format!("Please choose Yes or No for \"{}\".", f.title),
                                                            );
                                                            cx.notify();
                                                            return;
                                                        }
                                                        continue;
                                                    };
                                                    let b = val.eq_ignore_ascii_case("true");
                                                    summary.push(if b { "Yes".into() } else { "No".into() });
                                                    obj.insert(f.key.clone(), Value::Bool(b));
                                                }
                                                AgentElicitationFieldKind::Number => {
                                                    if text_val.is_empty() {
                                                        if f.required {
                                                            this.elicitation_validation_error.insert(
                                                                pid_accept.clone(),
                                                                format!("Please enter a number for \"{}\".", f.title),
                                                            );
                                                            cx.notify();
                                                            return;
                                                        }
                                                        continue;
                                                    }
                                                    if let Ok(n) = text_val.parse::<i64>() {
                                                        summary.push(text_val);
                                                        obj.insert(f.key.clone(), json!(n));
                                                    } else if let Ok(n) = text_val.parse::<f64>() {
                                                        summary.push(text_val);
                                                        obj.insert(f.key.clone(), json!(n));
                                                    } else {
                                                        this.elicitation_validation_error.insert(
                                                            pid_accept.clone(),
                                                            format!("\"{}\" must be a valid number.", f.title),
                                                        );
                                                        cx.notify();
                                                        return;
                                                    }
                                                }
                                                AgentElicitationFieldKind::Text => {
                                                    if text_val.is_empty() {
                                                        if f.required {
                                                            this.elicitation_validation_error.insert(
                                                                pid_accept.clone(),
                                                                format!("Please complete \"{}\".", f.title),
                                                            );
                                                            cx.notify();
                                                            return;
                                                        }
                                                        continue;
                                                    }
                                                    summary.push(text_val.clone());
                                                    obj.insert(f.key.clone(), Value::String(text_val));
                                                }
                                            }
                                        }
                                        let lbl = if summary.is_empty() {
                                            "Submitted".to_string()
                                        } else {
                                            let joined = summary.join(" · ");
                                            if joined.chars().count() > 64 {
                                                format!("{}…", joined.chars().take(63).collect::<String>())
                                            } else {
                                                joined
                                            }
                                        };
                                        this.clear_elicitation_state(&pid_accept);
                                        if let Some(sess) = &this.session {
                                            sess.respond_elicitation(
                                                &pid_accept,
                                                "accept",
                                                Some(Value::Object(obj)),
                                                &lbl,
                                            );
                                            this.poll_session(cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_compaction_divider(
        &self,
        id: &str,
        tokens_before: Option<u64>,
        tokens_after: Option<u64>,
        error: Option<&str>,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        let is_err = error.is_some();
        let label = format_compaction_divider_label(tokens_before, tokens_after, error);
        let line_color = if is_err {
            rgb_hex(0xEF4444).opacity(0.32)
        } else {
            tokens.border_subtle.opacity(0.85)
        };
        let label_color = if is_err {
            rgb_hex(0xFCA5A5)
        } else {
            tokens.text_faint
        };
        div()
            .id(SharedString::from(format!("compaction-divider-{id}")))
            .w_full()
            .py(px(10.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_1().h(px(1.0)).bg(line_color))
            .child(
                div()
                    .flex_none()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.5))
                    .text_color(label_color)
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(div().flex_1().h(px(1.0)).bg(line_color))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_irc_relay_block(
        &self,
        id: &str,
        direction: AgentIrcDirection,
        from: &str,
        to: &str,
        body: &str,
        status: Option<&str>,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let emerald = if is_dark {
            rgb_hex(0x22C55E)
        } else {
            rgb_hex(0x16A34A)
        };
        let fail_red = rgb_hex(0xF27983);
        let amber = rgb_hex(0xE8B968);

        let status_lower = status
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let is_failed = matches!(
            status_lower.as_str(),
            "failed" | "error" | "aborted" | "cancelled" | "canceled"
        );
        let is_cancelled = matches!(status_lower.as_str(), "aborted" | "cancelled" | "canceled");
        let is_done = matches!(
            status_lower.as_str(),
            "completed" | "done" | "ok" | "succeeded"
        );
        let is_delivered = matches!(
            status_lower.as_str(),
            "delivered" | "injected" | "sent" | "queued"
        );
        let is_sending = matches!(
            status_lower.as_str(),
            "sending" | "running" | "in_progress" | "pending"
        );
        let is_result_done = is_done
            || (direction == AgentIrcDirection::PushForwardToMain
                && id.starts_with("irc-result-")
                && !is_failed);

        let (accent, kind_label, icon) = match direction {
            AgentIrcDirection::PushbackToAgent => {
                if to.contains("/effort") || to.contains("/model") {
                    (tokens.accent, "Subagent Config", IconName::ArrowRight)
                } else {
                    (amber, "IRC → Subagent", IconName::ArrowRight)
                }
            }
            AgentIrcDirection::PushForwardToMain => {
                if is_failed {
                    (fail_red, "Subagent Failed", IconName::CircleX)
                } else if is_done || id.starts_with("irc-result-") {
                    (emerald, "Subagent Done → Main", IconName::Check)
                } else if !to.eq_ignore_ascii_case("main") {
                    (rgb_hex(0x5EB878), "IRC · Peer", IconName::ArrowRight)
                } else {
                    (rgb_hex(0x5EB878), "IRC → Main", IconName::ArrowLeft)
                }
            }
        };

        let raw_agent_name = match direction {
            AgentIrcDirection::PushbackToAgent => to,
            AgentIrcDirection::PushForwardToMain => from,
        };
        let worker_id = resolve_irc_worker_id(raw_agent_name);
        let has_worker = !worker_id.is_empty()
            && self
                .snapshot
                .subagents
                .iter()
                .any(|w| w.id == worker_id);
        let worker_id_owned = worker_id.to_string();

        let bg = accent.opacity(if is_dark { 0.085 } else { 0.075 });
        let border_c = accent.opacity(if is_dark { 0.34 } else { 0.38 });
        let status_label = status
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let status_pill: Option<AnyElement> = if is_result_done {
            Some(
                div()
                    .flex_shrink_0()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(emerald.opacity(0.18))
                    .border_1()
                    .border_color(emerald.opacity(0.42))
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(emerald)
                    .child(Icon::new(IconName::Check).size(px(10.0)).text_color(emerald))
                    .child("Done")
                    .into_any_element(),
            )
        } else if is_failed {
            Some(
                div()
                    .flex_shrink_0()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(fail_red.opacity(0.16))
                    .border_1()
                    .border_color(fail_red.opacity(0.42))
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fail_red)
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(px(10.0))
                            .text_color(fail_red),
                    )
                    .child(if is_cancelled { "Cancelled" } else { "Failed" })
                    .into_any_element(),
            )
        } else if is_delivered {
            let delivered_text = match status_lower.as_str() {
                "injected" => "Injected",
                "sent" => "Sent",
                "queued" => "Queued",
                _ => "Delivered",
            };
            Some(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(emerald.opacity(0.14))
                    .border_1()
                    .border_color(emerald.opacity(0.34))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(emerald)
                    .child(Icon::new(IconName::Check).size(px(9.5)).text_color(emerald))
                    .child(delivered_text)
                    .into_any_element(),
            )
        } else if is_sending {
            Some(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(amber.opacity(0.16))
                    .border_1()
                    .border_color(amber.opacity(0.38))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(amber)
                    .child("Sending…")
                    .into_any_element(),
            )
        } else {
            status_label.map(|st| {
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(if is_dark {
                        Hsla::white().opacity(0.08)
                    } else {
                        Hsla::black().opacity(0.06)
                    })
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .text_color(tokens.text_muted)
                    .child(st)
                    .into_any_element()
            })
        };

        let body_trimmed = body.trim();
        let body_key = format!("irc-body-{id}");
        let is_long_body = body_trimmed.chars().count() > 420 || body_trimmed.lines().count() > 8;
        let is_collapsed = self.rich_ui.is_output_collapsed(&body_key, is_long_body);
        let display_body = if is_long_body && is_collapsed {
            let line_clipped: String = body_trimmed
                .lines()
                .take(7)
                .collect::<Vec<_>>()
                .join("\n");
            let char_clipped: String = if line_clipped.chars().count() > 380 {
                line_clipped.chars().take(380).collect()
            } else {
                line_clipped
            };
            format!("{}…", char_clipped.trim_end())
        } else {
            body_trimmed.to_string()
        };
        let body_key_click = body_key;

        div()
            .id(SharedString::from(format!("irc-block-{id}")))
            .w_full()
            .rounded(px(9.5))
            .bg(bg)
            .border_1()
            .border_color(border_c)
            .overflow_hidden()
            .flex()
            .items_stretch()
            .child(div().w(px(3.5)).flex_shrink_0().bg(accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(12.0))
                    .py(px(8.5))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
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
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(icon)
                                            .size(px(11.5))
                                            .text_color(accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.8))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(accent)
                                            .child(kind_label),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("irc-agent-{id}")))
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(4.5))
                                            .bg(accent.opacity(0.16))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.2))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .when(has_worker, |d| {
                                                let wid = worker_id_owned.clone();
                                                d.cursor_pointer()
                                                    .hover(move |s| s.bg(accent.opacity(0.28)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.select_dock_task(
                                                            DockTaskRef::Worker(wid.clone()),
                                                            None,
                                                            cx,
                                                        );
                                                    }))
                                            })
                                            .child(format!("{from} → {to}")),
                                    ),
                            )
                            .when_some(status_pill, |el, pill| el.child(pill)),
                    )
                    .when(!display_body.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(12.2))
                                        .line_height(px(18.0))
                                        .text_color(tokens.text)
                                        .child({
                                            let ctx =
                                                self.rich_ui.cached_autolink_context(&self.cwd);
                                            let linked = term_core::autolink_agent_markdown(
                                                &display_body,
                                                &ctx,
                                            );
                                            render_smart_markdown_view(
                                                self,
                                                SharedString::from(format!("irc-md-{id}")),
                                                linked,
                                                false,
                                                tokens,
                                                cx,
                                            )
                                        }),
                                )
                                .when(is_long_body, |body_el| {
                                    body_el.child(
                                        div().flex().items_center().child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "irc-body-tog-{id}"
                                                )))
                                                .cursor_pointer()
                                                .px(px(6.0))
                                                .py(px(2.0))
                                                .rounded(px(4.5))
                                                .hover(move |s| s.bg(accent.opacity(0.16)))
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.2))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(accent)
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.rich_ui_mut().toggle_output_collapsed(
                                                        body_key_click.clone(),
                                                        true,
                                                    );
                                                    cx.notify();
                                                }))
                                                .child(if is_collapsed {
                                                    "Show full output"
                                                } else {
                                                    "Collapse"
                                                }),
                                        ),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn last_user_prompt_text(&self) -> Option<String> {
        self.snapshot.items.iter().rev().find_map(|item| {
            if let AgentTranscriptItem::User { text, .. } = item {
                let clean = sanitize_user_message_for_display(text);
                let trimmed = clean.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
            None
        })
    }

    fn render_notice_pill(
        &self,
        id: &str,
        text: &str,
        is_error: bool,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !is_error {
            return div()
                .id(SharedString::from(format!("notice-{id}")))
                .px(px(11.0))
                .py(px(6.5))
                .rounded(px(8.0))
                .bg(Hsla::white().opacity(0.05))
                .border_1()
                .border_color(Hsla::white().opacity(0.09))
                .text_size(px(11.5))
                .text_color(tokens.text_muted)
                .child(
                    SelectableText::new(
                        SharedString::from(format!("notice-txt-{id}")),
                        text.to_string(),
                    )
                    .in_paint_order(),
                )
                .into_any_element();
        }

        let suggested_cmd = extract_suggested_terminal_command(text);
        let retry_prompt = self.last_user_prompt_text();
        let copy_text = text.to_string();
        let has_session = self.session.is_some();
        let id_owned = id.to_string();

        div()
            .id(SharedString::from(format!("notice-{id_owned}")))
            .px(px(11.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .bg(rgb_hex(0xEF4444).opacity(0.14))
            .border_1()
            .border_color(rgb_hex(0xEF4444).opacity(0.35))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb_hex(0xFCA5A5))
                    .child(
                        SelectableText::new(
                            SharedString::from(format!("notice-err-txt-{id_owned}")),
                            text.to_string(),
                        )
                        .in_paint_order(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(suggested_cmd, |el, cmd| {
                        let btn_id = SharedString::from(format!("notice-run-{id_owned}"));
                        let label = format!("Run `{cmd}`");
                        let cmd_emit = cmd.clone();
                        el.child(
                            Button::new(btn_id)
                                .label(label)
                                .icon(IconName::Terminal)
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(move |_this, _, _, cx| {
                                    cx.emit(AgentPaneEvent::RunInTerminal {
                                        command: cmd_emit.clone(),
                                    });
                                })),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("notice-retry-{id_owned}")))
                            .label("Retry")
                            .icon(IconName::RotateCw)
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if has_session
                                    && let Some(prompt) = retry_prompt.as_deref()
                                {
                                    this.send_prompt_text(prompt, cx);
                                } else {
                                    this.restart_session(cx);
                                }
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("notice-copy-{id_owned}")))
                            .label("Copy")
                            .icon(IconName::Copy)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_text.clone(),
                                ));
                            })),
                    ),
            )
            .into_any_element()
    }

    // ── Click-In Subagent Worker Inspector ───────────────────────────────────

    fn render_worker_inspector(
        &self,
        worker: &AgentSubagentWorker,
        tokens: &ThemeTokens,
        stage_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (dot_color, role_bg) = subagent_role_colors(&worker.agent_role, worker.status);
        let is_running = worker.status == AgentToolStatus::Running;
        let is_failed = worker.status == AgentToolStatus::Failed;
        let is_dark = tokens.is_dark;
        let reduce_motion = cx.reduce_motion();
        let card_bg = if is_dark {
            rgb_hex(0x131518).opacity(0.86)
        } else {
            cx.theme().popover
        };
        let border_c = tokens.border_subtle;
        let hover_bg = tokens.hover_bg;
        let status_col = if is_failed {
            rgb_hex(0xF27983)
        } else if is_running {
            rgb_hex(0xE8B968)
        } else {
            rgb_hex(0x5EB878)
        };
        let status_label = if is_failed {
            "Failed"
        } else if is_running {
            "Running"
        } else {
            "Completed"
        };
        let smooth_pct = worker.completion_percent.map(|p| {
            spring_f32(
                SharedString::from(format!("worker-insp-pct-{}", worker.id)),
                p as f32 / 100.0,
                progress_spring(),
                window,
                cx,
            )
            .clamp(0.0, 1.0)
        });
        let prompt_reveal = (!worker.task_prompt.trim().is_empty())
            .then(|| {
                let prompt_text = worker.task_prompt.clone();
                let text_muted = tokens.text_muted;
                let inner_bg = if is_dark {
                    Hsla::white().opacity(0.03)
                } else {
                    Hsla::black().opacity(0.03)
                };
                smooth_reveal(
                    SharedString::from(format!("worker-prompt-rev-{}", worker.id)),
                    self.worker_prompt_expanded,
                    window,
                    cx,
                    move |_w, _cx| {
                        div()
                            .mt(px(6.0))
                            .p(px(10.0))
                            .rounded(px(7.0))
                            .bg(inner_bg)
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(text_muted)
                            .child(prompt_text)
                            .into_any_element()
                    },
                )
            })
            .flatten();

        let output_text = worker.final_output.clone().or_else(|| {
            (!worker.recent_output.is_empty()).then(|| worker.recent_output.join("\n"))
        });
        let worker_irc_messages: Vec<(&str, AgentIrcDirection, &str, &str, Option<&str>)> = self
            .snapshot
            .items
            .iter()
            .filter_map(|item| match item {
                AgentTranscriptItem::Irc {
                    id,
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } if resolve_irc_worker_id(from) == worker.id
                    || resolve_irc_worker_id(to) == worker.id =>
                {
                    Some((
                        id.as_str(),
                        *direction,
                        to.as_str(),
                        body.as_str(),
                        status.as_deref(),
                    ))
                }
                _ => None,
            })
            .collect();
        let _ = card_bg;
        let copy_key = format!("worker-out-{}", worker.id);
        let is_copied = self.is_copied(&copy_key);
        let pulse_alpha = 0.45 + 0.45 * (self.anim_phase * 1.5).sin().abs();

        let settle_px = if reduce_motion {
            0.0
        } else {
            (1.0 - stage_t) * 6.0
        };
        let stage_opacity = if reduce_motion {
            1.0
        } else {
            0.25 + 0.75 * stage_t
        };

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .opacity(stage_opacity)
            .child(
                div()
                    .id("agent-worker-inspector")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.worker_scroll)
                    .px(px(22.0))
                    .pt(px(14.0 + settle_px))
                    .pb(px(24.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(740.0))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            // Clean borderless editorial header
                            .child(
                                div()
                                    .pb(px(12.0))
                                    .border_b_1()
                                    .border_color(border_c)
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
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(if is_running {
                                                        div()
                                                            .w(px(7.5))
                                                            .h(px(7.5))
                                                            .flex_shrink_0()
                                                            .rounded_full()
                                                            .bg(status_col.opacity(pulse_alpha))
                                                            .into_any_element()
                                                    } else {
                                                        Icon::new(if is_failed {
                                                            IconName::CircleX
                                                        } else {
                                                            IconName::Check
                                                        })
                                                        .size(px(13.5))
                                                        .text_color(status_col)
                                                        .into_any_element()
                                                    })
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(15.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .child(worker.description.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(6.0))
                                                            .py(px(1.5))
                                                            .rounded_full()
                                                            .bg(role_bg)
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(3.5))
                                                            .text_size(px(10.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(tokens.text_muted)
                                                            .child(
                                                                Icon::new(subagent_role_icon(
                                                                    &worker.agent_role,
                                                                ))
                                                                .size(px(10.0))
                                                                .text_color(dot_color),
                                                            )
                                                            .child(worker.agent_role.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(status_col)
                                                    .child(status_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(12.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.8))
                                            .text_color(tokens.text_faint)
                                            .when_some(worker.resolved_model.clone(), |el, m| {
                                                el.child(shorten_model_label(&m))
                                            })
                                            .when_some(worker.resolved_thinking.clone(), |el, t| {
                                                el.child(short_effort_label(&t))
                                            })
                                            .child(format!("{} tools", worker.tool_count))
                                            .when(worker.tokens > 0, |el| {
                                                el.child(format!(
                                                    "{} tok",
                                                    format_tokens(worker.tokens)
                                                ))
                                            })
                                            .when(worker.cost_usd > 0.0, |el| {
                                                el.child(format!("${:.4}", worker.cost_usd))
                                            })
                                            .when(worker.duration_ms > 0, |el| {
                                                el.child(format_duration_ms(worker.duration_ms))
                                            }),
                                    )
                                    .when(is_running, |hdr| {
                                        hdr.child(render_task_card_progress_bar(
                                            self.anim_phase,
                                            smooth_pct,
                                            worker.status,
                                            tokens,
                                            reduce_motion,
                                        ))
                                    }),
                            )
                            // Quiet collapsible Task Prompt disclosure
                            .when(!worker.task_prompt.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .id("worker-prompt-toggle")
                                                .cursor_pointer()
                                                .px(px(6.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.worker_prompt_expanded =
                                                        !this.worker_prompt_expanded;
                                                    cx.notify();
                                                }))
                                                .child(
                                                    Icon::new(if self.worker_prompt_expanded {
                                                        IconName::ChevronDown
                                                    } else {
                                                        IconName::ChevronRight
                                                    })
                                                    .size(px(11.0))
                                                    .text_color(tokens.text_faint),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.2))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(tokens.text_muted)
                                                        .child("Prompt"),
                                                )
                                                .when(!self.worker_prompt_expanded, |r| {
                                                    r.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(11.2))
                                                            .text_color(tokens.text_faint)
                                                            .child(
                                                                worker
                                                                    .task_prompt
                                                                    .lines()
                                                                    .find(|l| !l.trim().is_empty())
                                                                    .unwrap_or("")
                                                                    .to_string(),
                                                            ),
                                                    )
                                                }),
                                        )
                                        .when_some(prompt_reveal, |p, body| p.child(body)),
                                )
                            })
                            // Live thinking intent (when running)
                            .when_some(
                                worker
                                    .last_intent
                                    .as_deref()
                                    .and_then(extract_trimmed_message_preview)
                                    .filter(|s| !s.is_empty()),
                                |el, intent| {
                                    el.child(
                                        div()
                                            .pl(px(10.0))
                                            .border_l_2()
                                            .border_color(tokens.accent.opacity(0.45))
                                            .text_size(px(12.2))
                                            .italic()
                                            .text_color(tokens.text_muted)
                                            .child(intent),
                                    )
                                },
                            )
                            // Borderless live tool stream
                            .when(
                                worker.current_tool.is_some() || !worker.recent_tools.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text_faint)
                                                    .child("Activity"),
                                            )
                                            .when_some(worker.current_tool.clone(), |el2, ct| {
                                                let args = worker
                                                    .current_tool_args
                                                    .clone()
                                                    .unwrap_or_default();
                                                el2.child(
                                                    div()
                                                        .px(px(8.0))
                                                        .py(px(5.0))
                                                        .rounded(px(6.0))
                                                        .bg(rgb_hex(0xE8B968).opacity(0.08))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(11.2))
                                                        .text_color(rgb_hex(0xE8B968))
                                                        .child(
                                                            div()
                                                                .w(px(6.0))
                                                                .h(px(6.0))
                                                                .rounded_full()
                                                                .bg(rgb_hex(0xE8B968)
                                                                    .opacity(pulse_alpha)),
                                                        )
                                                        .child(ct)
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_color(tokens.text_muted)
                                                                .child(args),
                                                        ),
                                                )
                                            })
                                            .children(worker.recent_tools.iter().rev().take(18).map(
                                                |rt| {
                                                    div()
                                                        .px(px(4.0))
                                                        .py(px(1.5))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(11.0))
                                                        .text_color(tokens.text_muted)
                                                        .child(
                                                            Icon::new(IconName::Check)
                                                                .size(px(10.0))
                                                                .text_color(
                                                                    rgb_hex(0x5EB878).opacity(0.85),
                                                                ),
                                                        )
                                                        .child(rt.tool.clone())
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_color(tokens.text_faint)
                                                                .child(rt.args.clone()),
                                                        )
                                                },
                                            )),
                                    )
                                },
                            )
                            // Worker IRC feed
                            .when(!worker_irc_messages.is_empty(), |el| {
                                let emerald = if is_dark {
                                    rgb_hex(0x22C55E)
                                } else {
                                    rgb_hex(0x16A34A)
                                };
                                let fail_red = rgb_hex(0xF27983);
                                let amber = rgb_hex(0xE8B968);
                                let peer_green = rgb_hex(0x5EB878);
                                let item_bg = if is_dark {
                                    Hsla::white().opacity(0.03)
                                } else {
                                    Hsla::black().opacity(0.03)
                                };
                                el.child(
                                    div()
                                        .pt(px(12.0))
                                        .border_t_1()
                                        .border_color(border_c)
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text_faint)
                                                .child("IRC Messages"),
                                        )
                                        .children(worker_irc_messages.into_iter().map(
                                            |(msg_id, dir, to, body, status)| {
                                                let st_lower = status
                                                    .map(|s| s.trim().to_ascii_lowercase())
                                                    .unwrap_or_default();
                                                let is_msg_failed = matches!(
                                                    st_lower.as_str(),
                                                    "failed"
                                                        | "error"
                                                        | "aborted"
                                                        | "cancelled"
                                                        | "canceled"
                                                );
                                                let is_msg_done = matches!(
                                                    st_lower.as_str(),
                                                    "completed" | "done" | "ok" | "succeeded"
                                                ) || (dir == AgentIrcDirection::PushForwardToMain
                                                    && msg_id.starts_with("irc-result-")
                                                    && !is_msg_failed);
                                                let is_msg_delivered = matches!(
                                                    st_lower.as_str(),
                                                    "delivered" | "injected" | "sent" | "queued"
                                                );
                                                let is_msg_sending = matches!(
                                                    st_lower.as_str(),
                                                    "sending"
                                                        | "running"
                                                        | "in_progress"
                                                        | "pending"
                                                );

                                                let (dir_label, dir_col) = match dir {
                                                    AgentIrcDirection::PushbackToAgent => {
                                                        ("Main → Worker", amber)
                                                    }
                                                    AgentIrcDirection::PushForwardToMain => {
                                                        if to.eq_ignore_ascii_case("main") {
                                                            (
                                                                "Worker → Main",
                                                                if is_msg_failed {
                                                                    fail_red
                                                                } else {
                                                                    emerald
                                                                },
                                                            )
                                                        } else {
                                                            ("Worker → Peer", peer_green)
                                                        }
                                                    }
                                                };

                                                let st_pill: Option<(String, Hsla)> = if is_msg_done
                                                {
                                                    Some(("Done".to_string(), emerald))
                                                } else if is_msg_failed {
                                                    let lbl = if matches!(
                                                        st_lower.as_str(),
                                                        "aborted" | "cancelled" | "canceled"
                                                    ) {
                                                        "Cancelled"
                                                    } else {
                                                        "Failed"
                                                    };
                                                    Some((lbl.to_string(), fail_red))
                                                } else if is_msg_delivered {
                                                    let lbl = match st_lower.as_str() {
                                                        "injected" => "Injected",
                                                        "sent" => "Sent",
                                                        "queued" => "Queued",
                                                        _ => "Delivered",
                                                    };
                                                    Some((lbl.to_string(), emerald))
                                                } else if is_msg_sending {
                                                    Some(("Sending…".to_string(), amber))
                                                } else {
                                                    status
                                                        .map(str::trim)
                                                        .filter(|s| !s.is_empty())
                                                        .map(|s| (s.to_string(), tokens.text_muted))
                                                };

                                                let trimmed = body.trim();
                                                let preview = if trimmed.chars().count() > 280 {
                                                    let clipped: String =
                                                        trimmed.chars().take(280).collect();
                                                    format!("{}…", clipped.trim_end())
                                                } else {
                                                    trimmed.to_string()
                                                };

                                                div()
                                                    .id(SharedString::from(format!(
                                                        "worker-irc-{msg_id}"
                                                    )))
                                                    .px(px(10.0))
                                                    .py(px(7.0))
                                                    .rounded(px(7.0))
                                                    .bg(item_bg)
                                                    .border_1()
                                                    .border_color(dir_col.opacity(0.26))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap(px(8.0))
                                                            .child(
                                                                div()
                                                                    .px(px(6.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(dir_col.opacity(0.16))
                                                                    .font_family(
                                                                        tokens.ui_mono.clone(),
                                                                    )
                                                                    .text_size(px(9.8))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(dir_col)
                                                                    .child(dir_label),
                                                            )
                                                            .when_some(st_pill, |r, (lbl, col)| {
                                                                r.child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .px(px(6.0))
                                                                        .py(px(1.0))
                                                                        .rounded_full()
                                                                        .bg(col.opacity(0.16))
                                                                        .border_1()
                                                                        .border_color(
                                                                            col.opacity(0.36),
                                                                        )
                                                                        .font_family(
                                                                            tokens.ui_mono.clone(),
                                                                        )
                                                                        .text_size(px(9.2))
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(col)
                                                                        .child(lbl),
                                                                )
                                                            }),
                                                    )
                                                    .when(!preview.is_empty(), |card| {
                                                        card.child(
                                                            div()
                                                                .text_size(px(11.8))
                                                                .line_height(px(17.0))
                                                                .text_color(tokens.text_muted)
                                                                .child(preview),
                                                        )
                                                    })
                                            },
                                        )),
                                )
                            })
                            // Borderless editorial Output section
                            .when_some(output_text, |el, out| {
                                let out_copy = out.clone();
                                let key_copy = copy_key.clone();
                                el.child(
                                    div()
                                        .pt(px(12.0))
                                        .border_t_1()
                                        .border_color(border_c)
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(tokens.text_faint)
                                                        .child("Output"),
                                                )
                                                .child(
                                                    Button::new("worker-copy-output")
                                                        .icon(if is_copied {
                                                            IconName::Check
                                                        } else {
                                                            IconName::Copy
                                                        })
                                                        .label(if is_copied {
                                                            "Copied"
                                                        } else {
                                                            "Copy"
                                                        })
                                                        .ghost()
                                                        .xsmall()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_text_with_feedback(
                                                                    key_copy.clone(),
                                                                    out_copy.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.2))
                                                .line_height(px(20.5))
                                                .text_color(tokens.text)
                                                .child({
                                                    let ctx = self
                                                        .rich_ui
                                                        .cached_autolink_context(&self.cwd);
                                                    let linked = term_core::autolink_agent_markdown(
                                                        &out, &ctx,
                                                    );
                                                    render_smart_markdown_view(
                                                        self,
                                                        SharedString::from(format!(
                                                            "worker-md-{}",
                                                            worker.id
                                                        )),
                                                        linked,
                                                        false,
                                                        tokens,
                                                        cx,
                                                    )
                                                }),
                                        ),
                                )
                            })
                            .when_some(worker.error.clone(), |el, err| {
                                el.child(self.render_notice_pill("worker-err", &err, true, tokens, cx))
                            }),
                    ),
            )
            .vertical_scrollbar(&self.worker_scroll)
            .into_any_element()
    }

    fn render_bg_job_inspector(
        &self,
        job: &AgentToolCall,
        tokens: &ThemeTokens,
        stage_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let is_running = job.status == AgentToolStatus::Running;
        let reduce_motion = cx.reduce_motion();
        let card_bg = translucent_theme_surface(tokens, 0.03, 0.72);
        let border_c = tokens.border_subtle;
        let settle_px = if reduce_motion {
            0.0
        } else {
            (1.0 - stage_t) * 6.0
        };
        let stage_opacity = if reduce_motion {
            1.0
        } else {
            0.25 + 0.75 * stage_t
        };
        let status_col = tool_status_color(job.status);
        let cmd_preview = extract_command_preview(&job.input_json, &job.title);
        let output_body = if !job.terminal_output.trim().is_empty() {
            job.terminal_output.clone()
        } else if !job.output_text.trim().is_empty() {
            job.output_text.clone()
        } else {
            "Waiting for output…".to_string()
        };

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .opacity(stage_opacity)
            .child(
                div()
                    .id("agent-bg-job-inspector")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.worker_scroll)
                    .px(px(20.0))
                    .pt(px(14.0 + settle_px))
                    .pb(px(20.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(780.0))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .rounded(px(11.0))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(if is_running {
                                        status_col.opacity(0.38)
                                    } else {
                                        border_c
                                    })
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .p(px(13.0))
                                            .flex()
                                            .flex_col()
                                            .gap(px(7.0))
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
                                                            .gap(px(7.0))
                                                            .child(if is_running {
                                                                render_working_ring(self.anim_phase, 12.5, tokens)
                                                            } else {
                                                                Icon::new(if job.status == AgentToolStatus::Failed {
                                                                    IconName::CircleX
                                                                } else {
                                                                    IconName::Check
                                                                })
                                                                .size(px(12.5))
                                                                .text_color(status_col)
                                                                .into_any_element()
                                                            })
                                                            .child(
                                                                Icon::new(IconName::SquareTerminal)
                                                                    .size(px(12.5))
                                                                    .text_color(tokens.text_muted),
                                                            )
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .text_size(px(13.0))
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(tokens.text)
                                                                    .child(job.title.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(10.5))
                                                            .text_color(tokens.text_faint)
                                                            .child(job.category.badge_label()),
                                                    ),
                                            )
                                            .when(!cmd_preview.is_empty() && cmd_preview != job.title, |el| {
                                                el.child(
                                                    div()
                                                        .px(px(8.0))
                                                        .py(px(5.0))
                                                        .rounded(px(6.0))
                                                        .bg(if is_dark {
                                                            Hsla::white().opacity(0.04)
                                                        } else {
                                                            Hsla::black().opacity(0.04)
                                                        })
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(11.0))
                                                        .text_color(tokens.text_muted)
                                                        .child(cmd_preview),
                                                )
                                            }),
                                    )
                                    .child(render_task_card_progress_bar(
                                        self.anim_phase,
                                        None,
                                        job.status,
                                        tokens,
                                        reduce_motion,
                                    )),
                            )
                            .child(
                                div()
                                    .p(px(13.0))
                                    .rounded(px(10.0))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(border_c)
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.5))
                                    .line_height(px(17.5))
                                    .text_color(tokens.text)
                                    .child(output_body),
                            ),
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
        let composer_shape = settings.agent_composer_shape;
        let composer_layout = settings.agent_composer_layout;
        let col_max_w = settings.agent_transcript_width.max_width_px();
        let is_full_extended = composer_shape == AgentComposerShape::FullExtended;
        let full_bleed_dock = is_full_extended && !hero_mode;
        let is_chat_bubble = composer_shape == AgentComposerShape::ChatBubble;
        let is_working = self.snapshot.status.is_busy();
        let composer_bg = match composer_shape {
            AgentComposerShape::FullExtended => translucent_theme_surface(tokens, 0.02, 0.78),
            AgentComposerShape::ChatBubble => translucent_theme_surface(tokens, 0.06, 0.72),
            AgentComposerShape::FloatingCard | AgentComposerShape::DockedFlat => {
                translucent_theme_surface(tokens, 0.035, 0.72)
            }
        };
        let border_c = if is_working {
            tokens.accent.opacity(if is_dark { 0.36 } else { 0.42 })
        } else if is_chat_bubble {
            if is_dark {
                Hsla::white().opacity(0.14)
            } else {
                Hsla::black().opacity(0.11)
            }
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
        let anim_phase = self.anim_phase;
        let reduce_motion = cx.reduce_motion();
        let build_top_shimmer = |shape: AgentComposerShape, full_bleed: bool| -> AnyElement {
            let inset_x = if full_bleed {
                0.0
            } else {
                match shape {
                    AgentComposerShape::FullExtended => 0.0,
                    AgentComposerShape::DockedFlat => 4.0,
                    AgentComposerShape::FloatingCard => 10.0,
                    AgentComposerShape::ChatBubble => 16.0,
                }
            };
            div()
                .absolute()
                .top_0()
                .left(px(inset_x))
                .right(px(inset_x))
                .h(px(2.0))
                .overflow_hidden()
                .when(!full_bleed, |d| d.rounded_full())
                .child(render_streaming_shimmer_bar(
                    anim_phase,
                    tokens,
                    2.0,
                    reduce_motion,
                ))
                .into_any_element()
        };

        let model_opt = self.snapshot.config_option("model");
        let thinking_opt = self
            .snapshot
            .config_option("thought_level")
            .or_else(|| self.snapshot.config_option("thinking"));
        let mode_opt = self.snapshot.config_option("mode");

        let (fallback_model_id, fallback_model_label) =
            self.agent_kind.default_model_placeholder();
        let model_raw_id = model_opt
            .map(|o| o.current_value.clone())
            .unwrap_or_else(|| fallback_model_id.to_string());
        let model_label = model_opt
            .map(|o| shorten_model_label(o.current_label()))
            .unwrap_or_else(|| fallback_model_label.to_string());
        let (prov_key, prov_name, _, prov_col) = infer_provider_meta(&model_raw_id);
        let model_has_provider_prefix = model_raw_id.contains('/');
        let model_tooltip = if model_has_provider_prefix {
            format!("{prov_name} · {model_raw_id}")
        } else {
            format!("{prov_name} · {model_label}")
        };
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
        let slash_lookup = self
            .slash_cycle_query
            .as_deref()
            .unwrap_or(current_input.as_str());
        let slash_matches = matching_slash_commands(
            slash_lookup,
            &self.snapshot.slash_commands,
            &self.installed_skills,
        );
        let bash_preview_mode = {
            let trimmed = current_input.trim_start();
            if trimmed.starts_with("!!") {
                Some(("!! BASH · local only", true))
            } else if trimmed.starts_with('!')
                || trimmed.starts_with("/bash ")
                || trimmed.starts_with("/sh ")
            {
                Some(("! BASH · runs in workspace", false))
            } else {
                None
            }
        };

        // Compact single-row composer folding when `keep_composer_open == false` & unfocused
        if !hero_mode
            && !settings.agent_keep_composer_open
            && !self.composer_focused
            && current_input.trim().is_empty()
            && self.pending_attachments.is_empty()
            && self.overlay == ActiveOverlay::None
            && !is_working
        {
            let title = self
                .snapshot
                .session_title
                .clone()
                .unwrap_or_else(|| "Continue conversation…".to_string());
            let pct = self.snapshot.usage.context_percent();
            let collapsed_row = div()
                .w_full()
                .when(full_bleed_dock, |d| {
                    d.when_some(col_max_w, |el, mw| el.max_w(px(mw))).mx_auto()
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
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
                );
            return div()
                .id("composer-collapsed-bar")
                .relative()
                .cursor_pointer()
                .w_full()
                .h(px(if full_bleed_dock { 42.0 } else { 38.0 }))
                .px(px(if full_bleed_dock { 22.0 } else { 14.0 }))
                .when(full_bleed_dock, |d| {
                    d.border_t_1()
                        .border_color(border_c)
                        .shadow(top_dock_shadows(is_dark))
                })
                .when(!full_bleed_dock, |d| {
                    let r = match composer_shape {
                        AgentComposerShape::ChatBubble => 19.0,
                        AgentComposerShape::DockedFlat => 9.0,
                        AgentComposerShape::FloatingCard | AgentComposerShape::FullExtended => 13.0,
                    };
                    d.rounded(px(r))
                        .border_1()
                        .border_color(border_c)
                        .when(is_chat_bubble, |b| b.shadow(bubble_composer_shadows(is_dark)))
                })
                .bg(composer_bg)
                .hover(move |s| s.border_color(rgb_hex(0x8AC5BD).opacity(0.42)))
                .flex()
                .items_center()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.composer_focused = true;
                    this.composer.read(cx).focus_handle(cx).focus(window, cx);
                    cx.notify();
                }))
                .child(collapsed_row)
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

        let bg_jobs_running = self.running_background_jobs_count();
        let has_workers =
            show_workers && (!self.snapshot.subagents.is_empty() || bg_jobs_running > 0);
        let total_pending_approvals = pending_perms + pending_asks;
        let oldest_pending_approval = self.snapshot.items.iter().find(|it| match it {
            AgentTranscriptItem::Permission(p) => p.resolved.is_none(),
            AgentTranscriptItem::Elicitation(e) => e.resolved.is_none(),
            _ => false,
        });
        let queue_reveal = if !self.snapshot.queued_messages.is_empty() {
            let queued_snapshot = self.snapshot.queued_messages.clone();
            let hover_bg_q = hover_bg;
            let text_faint_q = tokens.text_faint;
            let text_muted_q = tokens.text_muted;
            let text_q = tokens.text;
            let border_q = tokens.border_subtle;
            smooth_reveal(
                ("agent-queue-reveal", pane_key),
                self.queue_expanded,
                window,
                cx,
                move |_window, cx| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(queued_snapshot.iter().map(|q| {
                            let is_steering = q.is_steering;
                            let id_send = q.id.clone();
                            let id_rm = q.id.clone();
                            div()
                                .id(SharedString::from(format!("queue-item-{}", q.id)))
                                .pl(px(17.0))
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
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_none()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(if is_steering {
                                                    rgb_hex(0xE8B968).opacity(0.14)
                                                } else {
                                                    rgb_hex(0x8AC5BD).opacity(0.14)
                                                })
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_steering {
                                                    rgb_hex(0xE8B968)
                                                } else {
                                                    rgb_hex(0x8AC5BD)
                                                })
                                                .child(if is_steering { "Sent" } else { "Queued" }),
                                        )
                                        .when(!q.images.is_empty(), |row| {
                                            let img_label = if q.images.len() == 1 {
                                                "1 image".to_string()
                                            } else {
                                                format!("{} images", q.images.len())
                                            };
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(Hsla::white().opacity(0.08))
                                                    .text_size(px(10.0))
                                                    .text_color(text_muted_q)
                                                    .child(img_label),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(text_muted_q)
                                                .child(if q.text.trim().is_empty() {
                                                    "[Image attachment]".to_string()
                                                } else {
                                                    sanitize_user_message_for_display(&q.text)
                                                        .into_owned()
                                                }),
                                        ),
                                )
                                .child({
                                    let id_force = id_send.clone();
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .when(!is_steering, |row| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "queue-send-{}",
                                                        id_send
                                                    )))
                                                    .cursor_pointer()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.5))
                                                    .border_1()
                                                    .border_color(border_q)
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(text_q)
                                                    .hover(move |s| s.bg(hover_bg_q))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(sess) = &this.session {
                                                            this.last_queued_msg = None;
                                                            sess.promote_queued_message(Some(
                                                                &id_send,
                                                            ));
                                                            this.poll_session(cx);
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child("Steer"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "queue-force-{}",
                                                    id_force
                                                )))
                                                .cursor_pointer()
                                                .px(px(6.5))
                                                .py(px(1.5))
                                                .rounded(px(4.5))
                                                .bg(rgb_hex(0xE8B968).opacity(0.14))
                                                .border_1()
                                                .border_color(rgb_hex(0xE8B968).opacity(0.35))
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb_hex(0xE8B968))
                                                .hover(move |s| s.bg(rgb_hex(0xE8B968).opacity(0.24)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        this.last_queued_msg = None;
                                                        sess.interrupt_and_send_queued(Some(
                                                            &id_force,
                                                        ));
                                                        this.poll_session(cx);
                                                        cx.notify();
                                                    }
                                                }))
                                                .child("Move to Session ↵"),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "queue-rm-{}",
                                                    id_rm
                                                )))
                                                .cursor_pointer()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(4.5))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(hover_bg_q))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        sess.remove_queued_message(&id_rm);
                                                        if this
                                                            .last_queued_msg
                                                            .as_ref()
                                                            .is_some_and(|(id, _)| id == &id_rm)
                                                        {
                                                            this.last_queued_msg = None;
                                                        }
                                                        this.poll_session(cx);
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(
                                                    Icon::new(IconName::X)
                                                        .size(px(10.0))
                                                        .text_color(text_faint_q),
                                                ),
                                        )
                                })
                        }))
                        .into_any_element()
                },
            )
        } else {
            None
        };
        let todo_trigger_el = (!hero_mode && !self.snapshot.plan.is_empty())
            .then(|| self.render_composer_todo_button(tokens, window, cx));

        let is_inspecting_sub =
            self.inspecting_worker_id.is_some() || self.inspecting_bg_job_id.is_some();
        let show_ctx_chip = (show_ctx_line || settings.agent_show_context_ring)
            && !hero_mode
            && !is_inspecting_sub
            && self.snapshot.usage.context_window > 0;
        let show_status_row = !hero_mode
            && (is_streaming
                || pending_perms > 0
                || pending_asks > 0
                || self.snapshot.compaction.is_some()
                || self.snapshot.retry.is_some()
                || todo_trigger_el.is_some()
                || show_ctx_chip);

        let ctx_chip_el = show_ctx_chip.then(|| {
            let pct_str = format_context_percent(&self.snapshot.usage);
            let used_str = format_tokens(self.snapshot.usage.context_tokens);
            let cost_part = if self.snapshot.usage.cost_usd > 0.0005 {
                format!(" · ${:.3}", self.snapshot.usage.cost_usd)
            } else {
                String::new()
            };
            let tip = format!(
                "{pct_str} context ({used_str} / {ctx_window_label}{cost_part}) — click for breakdown"
            );
            let ring_col = context_ring_color(ratio);
            let track_col = if is_dark {
                Hsla::white().opacity(0.14)
            } else {
                Hsla::black().opacity(0.14)
            };
            div()
                .id("composer-context-line")
                .cursor_pointer()
                .h(px(22.0))
                .px(px(6.0))
                .rounded_full()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap(px(4.5))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.overlay = if this.overlay == ActiveOverlay::ContextBreakdown {
                        ActiveOverlay::None
                    } else {
                        ActiveOverlay::ContextBreakdown
                    };
                    cx.notify();
                }))
                .child(render_progress_ring(
                    smooth_ctx_ratio,
                    11.0,
                    1.8,
                    ring_col,
                    track_col,
                ))
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child(pct_str),
                )
                .into_any_element()
        });

        // Build upper accessories: ONE quiet 24px whisper status strip + approvals/queue only when active.
        let upper_accessories = div()
            .w_full()
            .when(full_bleed_dock, |d| d.px(px(22.0)))
            .child(
                div()
                    .w_full()
                    .when(full_bleed_dock, |d| {
                        d.when_some(col_max_w, |el, mw| el.max_w(px(mw))).mx_auto()
                    })
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
            // 1. Single quiet 24px status strip (elapsed time, approvals, todos, context %)
            .when(show_status_row, |el| {
                let pulse_alpha = 0.45 + 0.45 * (self.anim_phase * 1.4).sin().abs();
                el.child(
                    div()
                        .px(px(6.0))
                        .h(px(24.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(is_streaming, |r| {
                                    r.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.8))
                                            .text_color(tokens.text_muted)
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(tokens.accent.opacity(pulse_alpha)),
                                            )
                                            .child(
                                                turn_elapsed
                                                    .clone()
                                                    .unwrap_or_else(|| "Working".to_string()),
                                            ),
                                    )
                                })
                                .when(pending_perms > 0, |r| {
                                    r.child(
                                        div()
                                            .id("capsule-approvals")
                                            .cursor_pointer()
                                            .h(px(20.0))
                                            .px(px(7.5))
                                            .rounded_full()
                                            .bg(rgb_hex(0xEAB308).opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.5))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb_hex(0xFACC15))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.jump_to_latest(cx);
                                            }))
                                            .child(Icon::new(IconName::ShieldAlert).size(px(10.5)))
                                            .child(format!("{pending_perms} approval")),
                                    )
                                })
                                .when(pending_asks > 0, |r| {
                                    r.child(
                                        div()
                                            .id("capsule-asks")
                                            .cursor_pointer()
                                            .h(px(20.0))
                                            .px(px(7.5))
                                            .rounded_full()
                                            .bg(rgb_hex(0x60A5FA).opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.5))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb_hex(0x93C5FD))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.jump_to_latest(cx);
                                            }))
                                            .child("Needs input"),
                                    )
                                })
                                .when_some(self.snapshot.compaction.as_ref(), |r, c| {
                                    r.child(
                                        div()
                                            .h(px(20.0))
                                            .px(px(7.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0x4C847E).opacity(0.16))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.2))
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
                                            .h(px(20.0))
                                            .px(px(7.0))
                                            .rounded_full()
                                            .bg(rgb_hex(0xF59E0B).opacity(0.15))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.2))
                                            .text_color(rgb_hex(0xFCD34D))
                                            .child(format!(
                                                "Retry {}/{}",
                                                rt.attempt, rt.max_attempts
                                            )),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when_some(todo_trigger_el, |r, el| r.child(el))
                                .when_some(ctx_chip_el, |r, el| r.child(el)),
                        ),
                )
            })
            // 3b. OLDEST-FIRST PENDING APPROVAL / QUESTION QUEUE (`docs/emu-acp-audit.md`)
            //     Shows exactly ONE request at a time with `1 of N pending` badge so approvals
            //     never flood or hide the conversation!
            .when_some(oldest_pending_approval, |el, item| {
                let is_structured_form = matches!(item, AgentTranscriptItem::Elicitation(_));
                let body = match item {
                    AgentTranscriptItem::Permission(p) => {
                        self.render_permission_callout(p, tokens, cx)
                    }
                    AgentTranscriptItem::Elicitation(e) => {
                        self.render_elicitation_callout(e, tokens, cx)
                    }
                    _ => div().into_any_element(),
                };
                let dock_bg = if is_structured_form {
                    translucent_theme_surface(tokens, 0.04, 0.96)
                } else if is_dark {
                    rgb_hex(0x1C1810).opacity(0.92)
                } else {
                    rgb_hex(0xFFFBEB)
                };
                let dock_border = if is_structured_form {
                    tokens.accent.opacity(0.42)
                } else {
                    rgb_hex(0xEAB308).opacity(0.45)
                };
                let dock = div()
                    .rounded(px(if is_structured_form { 12.0 } else { 11.0 }))
                    .bg(dock_bg)
                    .border_1()
                    .border_color(dock_border)
                    .shadow(popover_shadows(is_dark))
                    .px(px(if is_structured_form { 14.0 } else { 12.0 }))
                    .py(px(if is_structured_form { 12.0 } else { 8.0 }))
                    .max_h(px(if is_structured_form { 520.0 } else { 220.0 }))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(total_pending_approvals > 1, |c| {
                        c.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .px(px(6.5))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(tokens.accent.opacity(0.18))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.accent)
                                        .child(format!(
                                            "1 of {total_pending_approvals} pending"
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child("Each submission resolves this request"),
                                ),
                        )
                    })
                    .child(body);
                let dock_el: AnyElement = if is_structured_form {
                    dock.into_any_element()
                } else {
                    dock.overflow_y_scrollbar().into_any_element()
                };
                el.child(dock_el)
            })
            // 3b2. Per-turn Checkpoint Restore confirmation strip
            .when_some(self.confirm_restore_turn, |el, turn_num| {
                let preview = self.snapshot.checkpoints.preview_restore_turn(turn_num);
                let summary_text = if preview.is_empty() {
                    format!("No recorded edits to restore for turn #{turn_num}.")
                } else {
                    let list = preview
                        .iter()
                        .take(4)
                        .map(|(p, op)| format!("{op} {}", p.display()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    if preview.len() > 4 {
                        format!("{list} +{} more", preview.len() - 4)
                    } else {
                        list
                    }
                };
                el.child(
                    div()
                        .rounded(px(9.0))
                        .bg(rgb_hex(0xE8B968).opacity(0.12))
                        .border_1()
                        .border_color(rgb_hex(0xE8B968).opacity(0.40))
                        .px(px(10.0))
                        .py(px(7.0))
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
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(11.2))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .child(format!("Restore files before turn #{turn_num}?")),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_muted)
                                        .child(summary_text),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    Button::new("restore-turn-cancel")
                                        .label("Cancel")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_restore_turn = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("restore-turn-confirm")
                                        .label("Restore")
                                        .xsmall()
                                        .primary()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_restore_turn = None;
                                            if let Some(sess) = &this.session {
                                                let res = sess.with_checkpoints_mut(|store, cwd| {
                                                    store.restore_turn(cwd, turn_num)
                                                });
                                                match res {
                                                    Ok(paths) => {
                                                        sess.push_notice(
                                                            format!(
                                                                "Restored {} file(s) to checkpoint before turn #{turn_num}.",
                                                                paths.len()
                                                            ),
                                                            false,
                                                        );
                                                        cx.emit(AgentPaneEvent::CheckpointsChanged {
                                                            pane_id: this.pane_id,
                                                        });
                                                    }
                                                    Err(err) => {
                                                        sess.push_notice(
                                                            format!("Checkpoint restore failed: {err}"),
                                                            true,
                                                        );
                                                    }
                                                }
                                                this.poll_session(cx);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            // 3b3. Attached `@` Context Mentions & Quoted Excerpts chips
            .when(!self.attached_mentions.is_empty() || !self.quoted_excerpts.is_empty(), |el| {
                let is_dark_chip = tokens.is_dark;
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .children(self.attached_mentions.iter().map(|m| {
                            let key = m.key();
                            let lbl = m.label();
                            div()
                                .id(SharedString::from(format!("mention-chip-{key}")))
                                .px(px(7.5))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(tokens.accent.opacity(0.14))
                                .border_1()
                                .border_color(tokens.accent.opacity(0.36))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.accent)
                                .child(lbl)
                                .child(
                                    div()
                                        .id(SharedString::from(format!("mention-rm-{key}")))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.attached_mentions.retain(|x| x.key() != key);
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::X).size(px(9.5))),
                                )
                        }))
                        .children(self.quoted_excerpts.iter().map(|q| {
                            let qid = q.id.clone();
                            let preview: String = q
                                .text
                                .lines()
                                .next()
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .take(42)
                                .collect();
                            div()
                                .id(SharedString::from(format!("quote-chip-{qid}")))
                                .px(px(7.5))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(if is_dark_chip {
                                    Hsla::white().opacity(0.06)
                                } else {
                                    Hsla::black().opacity(0.05)
                                })
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(10.5))
                                .text_color(tokens.text_muted)
                                .child(Icon::new(IconName::Quote).size(px(9.5)).text_color(tokens.accent))
                                .child(format!("\"{preview}…\""))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("quote-rm-{qid}")))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.quoted_excerpts.retain(|x| x.id != qid);
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::X).size(px(9.5))),
                                )
                        })),
                )
            })
            // 3b4. `@` Context Mention fuzzy completion popover
            .when_some(
                extract_active_mention_query(self.composer.read(cx).value().as_ref()),
                |el, (at_byte, mq)| {
                    let candidates = self.matching_mention_candidates(&mq);
                    if candidates.is_empty() {
                        return el;
                    }
                    let sel_idx = self.mention_selected_idx.min(candidates.len() - 1);
                    el.child(
                        div()
                            .id("composer-mention-popover")
                            .w_full()
                            .max_h(px(180.0))
                            .overflow_y_scrollbar()
                            .p(px(5.0))
                            .rounded(px(10.0))
                            .bg(translucent_theme_surface(tokens, 0.04, 0.94))
                            .border_1()
                            .border_color(tokens.border_strong)
                            .shadow(popover_shadows(is_dark))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(candidates.into_iter().enumerate().map(|(i, (m, desc))| {
                                let is_sel = i == sel_idx;
                                let lbl = m.label();
                                let m_click = m.clone();
                                div()
                                    .id(SharedString::from(format!("mention-cand-{i}")))
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(6.5))
                                    .bg(if is_sel {
                                        tokens.accent.opacity(0.16)
                                    } else {
                                        Hsla::transparent_black()
                                    })
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.accept_composer_mention(m_click.clone(), at_byte, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.2))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if is_sel { tokens.accent } else { tokens.text })
                                            .child(lbl),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .child(desc),
                                    )
                            })),
                    )
                },
            )
            // 3c. Forked Context Banner (when started via `/btw` without an initial prompt)
            .when_some(self.pending_forked_context.as_ref().map(|(_, n)| *n), |el, turns| {
                el.child(
                    div()
                        .rounded(px(9.0))
                        .bg(tokens.accent.opacity(0.10))
                        .border_1()
                        .border_color(tokens.accent.opacity(0.32))
                        .px(px(10.0))
                        .py(px(5.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(10.8))
                                .text_color(tokens.accent)
                                .child(Icon::new(IconName::Sparkles).size(px(11.0)))
                                .child(format!(
                                    "Forked context attached ({turns} turn{}) — next message runs in this thread",
                                    if turns == 1 { "" } else { "s" }
                                )),
                        )
                        .child(
                            Button::new("btw-clear-ctx")
                                .icon(IconName::X)
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pending_forked_context = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            // 4. Sleek single-line queued / steering whisper strip (expands only when >1)
            .when(!self.snapshot.queued_messages.is_empty(), |el| {
                let total_q = self.snapshot.queued_messages.len();
                let first_q = &self.snapshot.queued_messages[0];
                let first_id_force = first_q.id.clone();
                let first_id_rm = first_q.id.clone();
                let first_steering = first_q.is_steering;
                let first_preview = if first_q.text.trim().is_empty() {
                    "[Image attachment]".to_string()
                } else {
                    sanitize_user_message_for_display(&first_q.text).into_owned()
                };
                let pill_bg = if is_dark {
                    Hsla::white().opacity(0.035)
                } else {
                    Hsla::black().opacity(0.035)
                };
                el.child(
                    div()
                        .rounded(px(8.0))
                        .bg(pill_bg)
                        .px(px(10.0))
                        .py(px(4.5))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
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
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if first_steering {
                                                    rgb_hex(0xE8B968)
                                                } else {
                                                    tokens.accent
                                                })
                                                .child(if first_steering { "↳ Sent" } else { "↳ Queued" }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.0))
                                                .text_color(tokens.text_muted)
                                                .child(first_preview),
                                        )
                                        .when(total_q > 1, |row| {
                                            row.child(
                                                div()
                                                    .id("queue-tray-toggle")
                                                    .cursor_pointer()
                                                    .flex_shrink_0()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(hover_bg)
                                                    .text_size(px(9.8))
                                                    .text_color(tokens.text_muted)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.queue_expanded = !this.queue_expanded;
                                                        cx.notify();
                                                    }))
                                                    .child(format!("+{}", total_q - 1)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .id("queue-inline-send")
                                                .cursor_pointer()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(5.0))
                                                .hover(move |s| s.bg(hover_bg))
                                                .text_size(px(10.2))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text_muted)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        this.last_queued_msg = None;
                                                        sess.interrupt_and_send_queued(Some(
                                                            &first_id_force,
                                                        ));
                                                        this.poll_session(cx);
                                                        cx.notify();
                                                    }
                                                }))
                                                .child("Send now ↵"),
                                        )
                                        .child(
                                            div()
                                                .id("queue-inline-rm")
                                                .cursor_pointer()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(4.5))
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        sess.remove_queued_message(&first_id_rm);
                                                        if this
                                                            .last_queued_msg
                                                            .as_ref()
                                                            .is_some_and(|(id, _)| id == &first_id_rm)
                                                        {
                                                            this.last_queued_msg = None;
                                                        }
                                                        this.poll_session(cx);
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(
                                                    Icon::new(IconName::X)
                                                        .size(px(10.0))
                                                        .text_color(tokens.text_faint),
                                                ),
                                        ),
                                ),
                        )
                        .when(total_q > 1, |outer| {
                            outer.when_some(queue_reveal, |qel, body| qel.child(body))
                        }),
                )
            }),
            );

        let paste_entity = cx.entity().downgrade();
        let att_border = if is_dark {
            Hsla::white().opacity(0.12)
        } else {
            Hsla::black().opacity(0.12)
        };
        let att_rm_bg = if is_dark {
            rgb_hex(0x161719).opacity(0.92)
        } else {
            Hsla::white().opacity(0.94)
        };
        let attach_btn_bg = if is_dark {
            Hsla::white().opacity(0.07)
        } else {
            Hsla::black().opacity(0.06)
        };
        let attach_btn_border = if is_dark {
            Hsla::white().opacity(0.10)
        } else {
            Hsla::black().opacity(0.10)
        };

        let is_bubble_layout = composer_layout == AgentComposerLayout::BubbleInline;

        let attachments_tray = (!self.pending_attachments.is_empty()).then(|| {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .children(self.pending_attachments.iter().map(|att| {
                    let att_id = att.data.id.clone();
                    let att_id_rm = att.data.id.clone();
                    let name = att.data.name.clone();
                    let tip = format!(
                        "{} · {}",
                        att.data.name,
                        format_byte_size(att.data.byte_len())
                    );
                    let preview = att.preview.clone();
                    let preview_click = att.preview.clone();
                    let name_click = name.clone();
                    div()
                        .relative()
                        .pt(px(5.0))
                        .pr(px(5.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("composer-att-{att_id}")))
                                .cursor_pointer()
                                .w(px(62.0))
                                .h(px(62.0))
                                .rounded(px(9.0))
                                .overflow_hidden()
                                .border_1()
                                .border_color(att_border)
                                .bg(attach_btn_bg)
                                .hover(|s| s.border_color(rgb_hex(0x8AC5BD).opacity(0.70)))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.lightbox_image =
                                        Some((name_click.clone(), preview_click.clone()));
                                    cx.notify();
                                }))
                                .child(img(preview).size_full().object_fit(ObjectFit::Cover)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("composer-att-rm-{att_id_rm}")))
                                .cursor_pointer()
                                .absolute()
                                .top_0()
                                .right_0()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_full()
                                .bg(att_rm_bg)
                                .border_1()
                                .border_color(att_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(tokens.text_muted)
                                .hover(|s| {
                                    s.text_color(tokens.text)
                                        .border_color(rgb_hex(0xEF4444).opacity(0.65))
                                })
                                .tooltip(|window, cx| Tooltip::new("Remove image").build(window, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_pending_attachment(&att_id_rm, cx);
                                }))
                                .child(Icon::new(IconName::X).size(px(10.0))),
                        )
                }))
                .into_any_element()
        });

        let attachment_notice_el = self.attachment_notice.as_ref().map(|(msg, _)| {
            div()
                .w_full()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(rgb_hex(0xEF4444).opacity(0.12))
                .border_1()
                .border_color(rgb_hex(0xEF4444).opacity(0.32))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(px(11.0))
                .text_color(tokens.text)
                .child(div().flex_1().min_w_0().truncate().child(msg.clone()))
                .child(
                    div()
                        .id("composer-att-notice-dismiss")
                        .cursor_pointer()
                        .p(px(2.0))
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.attachment_notice = None;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::X).size(px(11.0)).text_color(tokens.text_muted)),
                )
                .into_any_element()
        });

        let attach_btn = Button::new("composer-attach-btn")
            .icon(IconName::Plus)
            .ghost()
            .rounded(px(999.0))
            .accessibility_label("Attach image")
            .tooltip("Attach image… (or paste / drop)")
            .flex_shrink_0()
            .w(px(27.0))
            .h(px(27.0))
            .p_0()
            .bg(attach_btn_bg)
            .border_1()
            .border_color(attach_btn_border)
            .text_color(tokens.text_muted)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_attach_image_picker(window, cx);
            }));

        let textarea_el = Textarea::new(&self.composer)
            .appearance(false)
            .on_paste(move |item, window, cx| {
                paste_entity
                    .update(cx, |this, cx| this.handle_composer_paste(item, window, cx))
                    .unwrap_or(false)
            });

        let model_and_mode_controls = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(if is_bubble_layout { 6.0 } else { 7.0 }))
            // Model & Provider + Sailry Effort Slider trigger pill
            .child(
                div()
                    .id("composer-model-pill")
                    .relative()
                    .cursor_pointer()
                    .child(bounds_probe(Rc::clone(&self.popover_anchors.model_trigger)))
                    .h(px(if is_bubble_layout { 24.0 } else { 27.0 }))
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
                    .tooltip(move |w, cx| Tooltip::new(model_tooltip.clone()).build(w, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.overlay == ActiveOverlay::ModelAndProvider {
                            this.overlay = ActiveOverlay::None;
                        } else {
                            this.overlay = ActiveOverlay::ModelAndProvider;
                            let fh = this.model_search_input.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                        }
                        cx.notify();
                    }))
                    .when(show_provider_icon, |el| {
                        let badge_sz = if is_bubble_layout { 16.0 } else { 19.0 };
                        el.child(
                            div()
                                .w(px(badge_sz))
                                .h(px(badge_sz))
                                .rounded_full()
                                .bg(prov_col.opacity(0.18))
                                .border_1()
                                .border_color(prov_col.opacity(0.44))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_provider_svg(
                                    &prov_key,
                                    if is_bubble_layout { 10.0 } else { 11.5 },
                                    prov_col,
                                )),
                        )
                    })
                    .when(!show_provider_icon, |el| {
                        el.child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(thinking_effort_colors(&thinking_val, tokens).0),
                        )
                    })
                    .when(model_has_provider_prefix, |el| {
                        el.child(
                            div()
                                .max_w(px(90.0))
                                .truncate()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(prov_name.clone()),
                        )
                    })
                    .child(div().max_w(px(150.0)).truncate().child(model_label))
                    .child({
                        let (eff_fg, eff_bg) = thinking_effort_colors(&thinking_val, tokens);
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.5))
                            .bg(eff_bg)
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(eff_fg)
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
                                .text_color(eff_fg),
                            )
                            .child(thinking_val)
                    })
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
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(mo) = this.snapshot.config_option("mode")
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
            );

        // Context indicator now lives cleanly in the single top whisper status strip (no duplicate ring).
        let context_ring_el: Option<AnyElement> = None;

        let queue_and_send_controls = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(
                is_streaming
                    && (!self.composer.read(cx).value().trim().is_empty()
                        || !self.pending_attachments.is_empty()),
                |el| {
                    el.child(
                        div()
                            .id("composer-queue-btn")
                            .cursor_pointer()
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded_full()
                            .bg(rgb_hex(0x8AC5BD).opacity(0.16))
                            .border_1()
                            .border_color(rgb_hex(0x8AC5BD).opacity(0.35))
                            .hover(|s| s.opacity(0.88))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb_hex(0x8AC5BD))
                            .tooltip({
                                let sub_running = self.snapshot.active_subagent_count() > 0;
                                move |window, cx| {
                                    Tooltip::new(if sub_running {
                                        "Subagent running · Send immediately to main thread (Enter)"
                                    } else {
                                        "Queue (Enter) · Send now (Enter twice or ⌘Enter)"
                                    })
                                    .build(window, cx)
                                }
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_composer(false, window, cx);
                            }))
                            .child(if self.snapshot.active_subagent_count() > 0 {
                                "Send"
                            } else {
                                "Queue"
                            }),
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
                    .into_any_element()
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
                    .into_any_element()
            });

        // 6. Quiet Agent + Permissions & Sandbox + Repo/Branch + MCP footer strip (also holds model/mode in BubbleInline layout)
        let switcher_open = self.overlay == ActiveOverlay::AgentSwitcher;
        let sandbox_open = self.overlay == ActiveOverlay::SandboxPopover;
        let ws_open = self.overlay == ActiveOverlay::WorkspacePopover;
        let mcp_open = self.overlay == ActiveOverlay::McpDrawer;
        let mcp_count = self.snapshot.enabled_mcp_count();
        let active_agent = self.agent_kind;
        let agent_accent = rgb_hex(active_agent.accent_hex());
        let perm_icon = permission_mode_icon(self.permission_mode);
        let sandbox_icon = sandbox_mode_badge_icon(self.sandbox_mode);
        let offline_badge =
            self.sandbox_mode != AgentSandboxMode::Off && !self.sandbox_network_access;
        let policy_summary = self.current_sandbox_policy(cx).summary();
        let trigger_active_bg = if is_dark {
            Hsla::white().opacity(0.10)
        } else {
            Hsla::black().opacity(0.08)
        };

        let sandbox_and_repo_controls = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            // Active coding agent switcher trigger
            .child(
                div()
                    .id("composer-agent-switcher-btn")
                    .relative()
                    .h(px(24.0))
                    .child(bounds_probe(Rc::clone(&self.popover_anchors.agent_trigger)))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .when(switcher_open, |d| d.bg(trigger_active_bg))
                    .hover(move |s| s.bg(if switcher_open { trigger_active_bg } else { hover_bg }))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if switcher_open {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .tooltip(move |window, cx| {
                        Tooltip::new(format!(
                            "Active agent: {} ({}) — click to switch",
                            active_agent.display_name(),
                            active_agent.protocol_label()
                        ))
                        .build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overlay = if this.overlay == ActiveOverlay::AgentSwitcher {
                            ActiveOverlay::None
                        } else {
                            ActiveOverlay::AgentSwitcher
                        };
                        cx.notify();
                    }))
                    .child(render_provider_svg(
                        active_agent.brand_icon_key(),
                        12.0,
                        agent_accent,
                    ))
                    .child(active_agent.display_name())
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(10.5))
                            .text_color(tokens.text_faint),
                    ),
            )
            // Permissions & Sandbox dropdown trigger
            .child(
                div()
                    .id("composer-sandbox-btn")
                    .relative()
                    .h(px(24.0))
                    .child(bounds_probe(Rc::clone(&self.popover_anchors.sandbox_trigger)))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .when(sandbox_open, |d| d.bg(trigger_active_bg))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if sandbox_open {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .tooltip(move |window, cx| {
                        Tooltip::new(policy_summary.clone()).build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overlay = if this.overlay == ActiveOverlay::SandboxPopover {
                            ActiveOverlay::None
                        } else {
                            ActiveOverlay::SandboxPopover
                        };
                        cx.notify();
                    }))
                    .child(
                        Icon::new(perm_icon)
                            .size(px(12.5))
                            .text_color(if sandbox_open {
                                tokens.text
                            } else {
                                tokens.text_muted
                            }),
                    )
                    .child(self.permission_mode.label())
                    .when_some(sandbox_icon, |el, sb_ic| {
                        el.child(
                            Icon::new(sb_ic)
                                .size(px(12.5))
                                .text_color(tokens.text_muted),
                        )
                    })
                    .when(offline_badge, |el| {
                        el.child(
                            Icon::new(IconName::GlobeOff)
                                .size(px(11.5))
                                .text_color(tokens.text_faint),
                        )
                    })
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(10.5))
                            .text_color(tokens.text_faint),
                    ),
            )
            // Inline repo + LayerFS / git branch metadata
            .child(
                div()
                    .id("composer-checkout-inline")
                    .relative()
                    .min_w_0()
                    .child(bounds_probe(Rc::clone(&self.popover_anchors.workspace_trigger)))
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .when(ws_open, |d| d.bg(trigger_active_bg))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(11.5))
                    .text_color(if ws_open {
                        tokens.text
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Icon::new(if self.layerfs_workspace.is_some() {
                                    IconName::Layers
                                } else {
                                    IconName::Folder
                                })
                                .size(px(11.5))
                                .text_color(if self.layerfs_workspace.is_some() {
                                    rgb_hex(0x8AC5BD)
                                } else {
                                    tokens.text_muted
                                }),
                            )
                            .child(div().truncate().max_w(px(120.0)).child(
                                if let Some(ws) = &self.layerfs_workspace {
                                    ws.branch.clone()
                                } else {
                                    repo_name
                                },
                            )),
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
                                            .child(format!("{}", self.git_dirty_count)),
                                    )
                                }),
                        )
                    })
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(10.5))
                            .text_color(tokens.text_faint),
                    ),
            )
            // MCP servers drawer trigger
            .child(
                div()
                    .id("composer-mcp-btn")
                    .relative()
                    .h(px(24.0))
                    .child(bounds_probe(Rc::clone(&self.popover_anchors.mcp_trigger)))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .when(mcp_open, |d| d.bg(trigger_active_bg))
                    .hover(move |s| s.bg(if mcp_open { trigger_active_bg } else { hover_bg }))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .text_color(if mcp_open {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .tooltip(|window, cx| Tooltip::new("Manage MCP servers").build(window, cx))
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
                            .text_color(if mcp_open {
                                tokens.text
                            } else {
                                tokens.text_muted
                            }),
                    )
                    .child(if mcp_count > 0 {
                        format!("MCP · {mcp_count}")
                    } else {
                        "MCP".to_string()
                    }),
            )
            // Session history drawer trigger
            .child({
                let hist_open = self.overlay == ActiveOverlay::SessionHistory;
                div()
                    .id("composer-history-btn")
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .when(hist_open, |d| d.bg(trigger_active_bg))
                    .hover(move |s| s.bg(if hist_open { trigger_active_bg } else { hover_bg }))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .text_color(if hist_open {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("Session history (⇧⌘H)").build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.overlay == ActiveOverlay::SessionHistory {
                            this.overlay = ActiveOverlay::None;
                            cx.notify();
                        } else {
                            this.open_history_overlay(window, cx);
                        }
                    }))
                    .child(
                        Icon::new(IconName::Clock)
                            .size(px(11.5))
                            .text_color(if hist_open {
                                tokens.text
                            } else {
                                tokens.text_muted
                            }),
                    )
                    .child("History")
            })
            // Dedicated Git & Agent Diff Review trigger (opens `PaneKind::DiffReview` split!)
            .when(
                self.git_dirty_count > 0
                    || !self.snapshot.checkpoints.reviews.is_empty()
                    || diff_add > 0
                    || diff_del > 0,
                |el| {
                    let agent_unreviewed = self.snapshot.checkpoints.reviews.len();
                    let file_count = if agent_unreviewed > 0 {
                        agent_unreviewed
                    } else {
                        self.git_dirty_count
                    };
                    el.child(
                        div()
                            .id("composer-diff-btn")
                            .cursor_pointer()
                            .h(px(24.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .text_color(tokens.text_muted)
                            .tooltip(|window, cx| {
                                Tooltip::new("Open Diff Review pane (/diff)").build(window, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let prefer_agent = !this.snapshot.checkpoints.reviews.is_empty();
                                this.open_diff_review(None, prefer_agent, cx);
                            }))
                            .child(
                                Icon::new(IconName::FilePen)
                                    .size(px(11.5))
                                    .text_color(tokens.text_muted),
                            )
                            .child(if file_count > 0 {
                                format!("Diff · {file_count}")
                            } else {
                                "Diff".to_string()
                            }),
                    )
                },
            );

        // Assemble composer body according to selected AgentComposerLayout
        let (composer_body, bubble_footer_model): (AnyElement, Option<AnyElement>) =
            match composer_layout {
                AgentComposerLayout::Standard => (
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(9.0))
                        .when_some(attachments_tray, |el, tray| el.child(tray))
                        .when_some(attachment_notice_el, |el, note| el.child(note))
                        .child(textarea_el)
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
                                        .gap(px(7.0))
                                        .child(attach_btn)
                                        .child(model_and_mode_controls),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .when_some(context_ring_el, |el, ring| el.child(ring))
                                        .child(queue_and_send_controls),
                                ),
                        )
                        .into_any_element(),
                    None,
                ),
                AgentComposerLayout::BubbleInline => (
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .when_some(attachments_tray, |el, tray| el.child(tray))
                        .when_some(attachment_notice_el, |el, note| el.child(note))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_end()
                                .gap(px(9.0))
                                .child(attach_btn)
                                .child(div().flex_1().min_w_0().pb(px(1.0)).child(textarea_el))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when_some(context_ring_el, |el, ring| el.child(ring))
                                        .child(queue_and_send_controls),
                                ),
                        )
                        .into_any_element(),
                    Some(model_and_mode_controls.into_any_element()),
                ),
                AgentComposerLayout::TopToolbar => (
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .pb(px(7.0))
                                .border_b_1()
                                .border_color(tokens.border_subtle.opacity(0.65))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(div().flex_1().min_w_0().child(model_and_mode_controls))
                                .when_some(context_ring_el, |el, ring| el.child(ring)),
                        )
                        .when_some(attachments_tray, |el, tray| el.child(tray))
                        .when_some(attachment_notice_el, |el, note| el.child(note))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_end()
                                .gap(px(9.0))
                                .child(attach_btn)
                                .child(div().flex_1().min_w_0().child(textarea_el))
                                .child(queue_and_send_controls),
                        )
                        .into_any_element(),
                    None,
                ),
            };

        let footer_strip = div()
            .w_full()
            .when(hero_mode && !full_bleed_dock, |d| {
                d.px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(10.0))
                    .bg(translucent_theme_surface(tokens, 0.03, 0.56))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .opacity(0.96)
            })
            .when(!(hero_mode && !full_bleed_dock), |d| {
                d.px(px(if full_bleed_dock { 0.0 } else { 6.0 }))
                    .pt(px(if full_bleed_dock { 3.0 } else { 2.0 }))
                    .opacity(0.78)
                    .hover(|s| s.opacity(1.0))
            })
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(bubble_footer_model, |el, mm| el.child(mm))
                    .child(sandbox_and_repo_controls),
            )
            .when(self.pending_policy_restart, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child("Applies after turn"),
                )
            })
            .into_any_element();

        let (box_footer, outer_footer) = if full_bleed_dock {
            (Some(footer_strip), None)
        } else {
            (None, Some(footer_strip))
        };

        // 5. OPENING SUBAGENTS / TASKS PANE PERCHED ABOVE THE COMPOSER
        // Rises smoothly out of the top edge of the chatbar (inset horizontally on floating
        // shapes so the elevated composer box sits cleanly in front of its bottom edge).
        let show_tasks_pane = has_workers && !hero_mode;
        let opening_tasks_pane = show_tasks_pane.then(|| {
            self.render_opening_tasks_pane(
                tokens,
                full_bleed_dock,
                col_max_w,
                composer_bg,
                border_c,
                window,
                cx,
            )
        });

        let (chassis_radius, pad_x, pad_t, pad_b) = match composer_shape {
            AgentComposerShape::FloatingCard => (15.0, 13.0, 10.0, 9.0),
            AgentComposerShape::FullExtended => (10.0, 15.0, 11.0, 10.0),
            AgentComposerShape::ChatBubble => {
                if is_bubble_layout {
                    (24.0, 16.0, 8.5, 8.5)
                } else {
                    (22.0, 16.0, 10.5, 9.5)
                }
            }
            AgentComposerShape::DockedFlat => (8.0, 13.0, 10.0, 9.0),
        };

        let bottom_slot: AnyElement = if is_inspecting_sub {
            let all_tasks = self.all_dock_tasks();
            let current_idx = self.inspected_task_index(&all_tasks);
            let total_tasks = all_tasks.len();

            let (role_icon, role_col, subject_title, status_badge_label, status_col, is_live_task) =
                if let Some(wid) = self.inspecting_worker_id.as_deref() {
                    if let Some(w) = self.snapshot.subagents.iter().find(|w| w.id == wid) {
                        let (r_col, _) = subagent_role_colors(&w.agent_role, w.status);
                        let (s_lbl, s_col, live) = match w.status {
                            AgentToolStatus::Running => ("Live", rgb_hex(0xE8B968), true),
                            AgentToolStatus::Completed => ("Done", rgb_hex(0x5EB878), false),
                            AgentToolStatus::Failed => ("Failed", rgb_hex(0xF27983), false),
                        };
                        (
                            subagent_role_icon(&w.agent_role),
                            r_col,
                            w.description.clone(),
                            s_lbl,
                            s_col,
                            live,
                        )
                    } else {
                        (
                            IconName::Cpu,
                            tokens.accent,
                            "Subagent".to_string(),
                            "Done",
                            rgb_hex(0x5EB878),
                            false,
                        )
                    }
                } else if let Some(jid) = self.inspecting_bg_job_id.as_deref() {
                    if let Some(tc) = self.snapshot.items.iter().find_map(|it| match it {
                        AgentTranscriptItem::Tool(tc) if tc.call_id == jid => Some(tc),
                        _ => None,
                    }) {
                        let live = tc.status == AgentToolStatus::Running;
                        (
                            IconName::SquareTerminal,
                            tokens.accent,
                            tc.title.clone(),
                            if live { "Live" } else { "Done" },
                            tool_status_color(tc.status),
                            live,
                        )
                    } else {
                        (
                            IconName::SquareTerminal,
                            tokens.accent,
                            "Background Job".to_string(),
                            "Live",
                            rgb_hex(0xE8B968),
                            true,
                        )
                    }
                } else {
                    (
                        IconName::Cpu,
                        tokens.accent,
                        "Task".to_string(),
                        "Done",
                        rgb_hex(0x5EB878),
                        false,
                    )
                };

            div()
                .w_full()
                .px(px(if full_bleed_dock { 22.0 } else { 12.0 }))
                .py(px(9.0))
                .child(
                    div()
                        .w_full()
                        .when(full_bleed_dock, |d| {
                            d.when_some(col_max_w, |el, mw| el.max_w(px(mw))).mx_auto()
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                // Prominent Return-to-Main button
                                .child(
                                    div()
                                        .id("inspector-back-main")
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .rounded(px(7.0))
                                        .bg(tokens.accent.opacity(if is_dark { 0.14 } else { 0.12 }))
                                        .border_1()
                                        .border_color(tokens.accent.opacity(0.36))
                                        .hover(move |s| {
                                            s.bg(tokens.accent.opacity(if is_dark { 0.22 } else { 0.18 }))
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .tooltip(|w, cx| {
                                            Tooltip::new("Return to Main Agent (Esc)").build(w, cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.inspecting_worker_id = None;
                                            this.inspecting_bg_job_id = None;
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(IconName::ArrowLeft)
                                                .size(px(11.5))
                                                .text_color(tokens.accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text)
                                                .child("Main"),
                                        )
                                        .child(
                                            div()
                                                .px(px(4.5))
                                                .py(px(0.5))
                                                .rounded(px(3.5))
                                                .bg(if is_dark {
                                                    Hsla::white().opacity(0.08)
                                                } else {
                                                    Hsla::black().opacity(0.07)
                                                })
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(tokens.text_muted)
                                                .child("esc"),
                                        ),
                                )
                                .child(div().w(px(1.0)).h(px(14.0)).bg(tokens.border_subtle))
                                .child(if is_live_task {
                                    render_working_ring(self.anim_phase, 11.5, tokens)
                                } else {
                                    Icon::new(role_icon)
                                        .size(px(12.5))
                                        .text_color(role_col)
                                        .into_any_element()
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(subject_title),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(status_col.opacity(0.14))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(status_col)
                                        .child(status_badge_label),
                                ),
                        )
                        // Right-side Prev / Counter / Next thread stepper
                        .when(total_tasks > 1, |el| {
                            let idx_display = current_idx.map(|i| i + 1).unwrap_or(1);
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .id("inspector-prev-task")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(px(6.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(|w, cx| {
                                                Tooltip::new("Previous thread ([ or ⌥←)").build(w, cx)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_inspected_task(-1, cx);
                                            }))
                                            .child(
                                                Icon::new(IconName::ChevronLeft)
                                                    .size(px(12.5))
                                                    .text_color(tokens.text_muted),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .px(px(4.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .child(format!("{idx_display}/{total_tasks}")),
                                    )
                                    .child(
                                        div()
                                            .id("inspector-next-task")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(px(6.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(|w, cx| {
                                                Tooltip::new("Next thread (] or ⌥→)").build(w, cx)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_inspected_task(1, cx);
                                            }))
                                            .child(
                                                Icon::new(IconName::ChevronRight)
                                                    .size(px(12.5))
                                                    .text_color(tokens.text_muted),
                                            ),
                                    ),
                            )
                        }),
                )
                .into_any_element()
        } else {
            div()
                .relative()
                .w_full()
                .when(full_bleed_dock, |d| {
                    d.px(px(22.0)).pt(px(12.0)).pb(px(10.0))
                })
                .when(!full_bleed_dock, |d| {
                    d.px(px(pad_x)).pt(px(pad_t)).pb(px(pad_b))
                })
                // Left-to-right theme-matched loading shimmer along the top of the chat bar while working
                .when(is_working, |d| {
                    d.child(build_top_shimmer(composer_shape, full_bleed_dock))
                })
                .child(
                    div()
                        .relative()
                        .w_full()
                        .when(full_bleed_dock, |d| {
                            d.when_some(col_max_w, |el, mw| el.max_w(px(mw))).mx_auto()
                        })
                        .flex()
                        .flex_col()
                        .gap(px(if full_bleed_dock { 6.0 } else { 0.0 }))
                        .child(composer_body)
                        .when_some(box_footer, |d, f| d.child(f))
                        // Anchored `/` Slash Command Completion Popover aligned directly with textarea
                        .when(full_bleed_dock && !slash_matches.is_empty(), |el| {
                            el.child(self.render_slash_popover(
                                &slash_matches,
                                hero_mode,
                                tokens,
                                slash_t,
                                cx,
                            ))
                        }),
                )
                .into_any_element()
        };

        let composer_box = div()
            .key_context("AgentComposer")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.emit(AgentPaneEvent::Focused(this.pane_id));
                    crate::browser_pane::ensure_gpui_first_responder(window, true);
                    if !this.has_secondary_input_focused(window, cx)
                        && !this.composer.read(cx).focus_handle(cx).is_focused(window)
                    {
                        this.composer.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &AgentComposerTab, window, cx| {
                this.handle_composer_slash_tab(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AgentComposerBackTab, window, cx| {
                this.handle_composer_slash_tab(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AgentComposerUp, window, cx| {
                this.handle_composer_slash_arrow(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AgentComposerDown, window, cx| {
                this.handle_composer_slash_arrow(1, window, cx);
            }))
            .relative()
            .w_full()
            .bg(composer_bg)
            .when_some(bash_preview_mode, |d, (label, local_only)| {
                let badge_col = if local_only {
                    rgb_hex(0xE8B968)
                } else {
                    rgb_hex(0x8AC5BD)
                };
                d.child(
                    div()
                        .px(px(if full_bleed_dock { 18.0 } else { 12.0 }))
                        .pt(px(6.0))
                        .pb(px(1.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(badge_col.opacity(0.15))
                                .border_1()
                                .border_color(badge_col.opacity(0.36))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_col)
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child("Press Enter to run directly (no LLM tokens)"),
                        ),
                )
            })
            .drag_over::<ExternalPaths>(|style, _, _, _| {
                style.border_color(rgb_hex(0x8AC5BD).opacity(0.85))
            })
            .when(full_bleed_dock, |d| {
                d.border_t_1()
                    .border_color(border_c)
                    .shadow(top_dock_shadows(is_dark))
            })
            .when(!full_bleed_dock, |d| {
                d.rounded(px(chassis_radius))
                    .border_1()
                    .border_color(border_c)
                    .when(composer_shape == AgentComposerShape::FloatingCard, |el| {
                        el.shadow(floating_shadows())
                    })
                    .when(composer_shape == AgentComposerShape::FullExtended, |el| {
                        el.shadow(top_dock_shadows(is_dark))
                    })
                    .when(composer_shape == AgentComposerShape::ChatBubble, |el| {
                        el.shadow(bubble_composer_shadows(is_dark))
                    })
            })
            .flex()
            .flex_col()
            .child(bottom_slot);

        let composer_assembly = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .when_some(opening_tasks_pane, |d, pane| d.child(pane))
            .child(composer_box);

        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(upper_accessories)
            .child(composer_assembly)
            .when(!is_inspecting_sub, |d| {
                d.when_some(outer_footer, |el, f| el.child(f))
            })
            // Anchored `/` Slash Command Completion Popover (outside overflow_hidden chassis so it never clips)
            .when(!is_inspecting_sub && !full_bleed_dock && !slash_matches.is_empty(), |el| {
                el.child(self.render_slash_popover(&slash_matches, hero_mode, tokens, slash_t, cx))
            })
            .into_any_element()
    }

    /// Active background job count (shell / eval / wait tools still running).
    fn running_background_jobs_count(&self) -> usize {
        self.snapshot
            .items
            .iter()
            .filter(|it| matches!(it, AgentTranscriptItem::Tool(tc) if is_background_job_tool(tc)))
            .count()
    }

    fn all_dock_tasks(&self) -> Vec<DockTaskRef> {
        let mut out = Vec::new();
        // Order matches dock rail: active subagents & running bg jobs first on the LEFT,
        // finished subagents to the right.
        for w in self
            .snapshot
            .subagents
            .iter()
            .rev()
            .filter(|w| w.status == AgentToolStatus::Running)
        {
            out.push(DockTaskRef::Worker(w.id.clone()));
        }
        for it in self.snapshot.items.iter().rev() {
            if let AgentTranscriptItem::Tool(tc) = it
                && is_background_job_tool(tc)
            {
                out.push(DockTaskRef::BgJob(tc.call_id.clone()));
            }
        }
        for w in self
            .snapshot
            .subagents
            .iter()
            .rev()
            .filter(|w| w.status != AgentToolStatus::Running)
        {
            out.push(DockTaskRef::Worker(w.id.clone()));
        }
        out
    }

    fn inspected_task_index(&self, tasks: &[DockTaskRef]) -> Option<usize> {
        if let Some(wid) = self.inspecting_worker_id.as_deref() {
            tasks
                .iter()
                .position(|t| matches!(t, DockTaskRef::Worker(id) if id == wid))
        } else if let Some(jid) = self.inspecting_bg_job_id.as_deref() {
            tasks
                .iter()
                .position(|t| matches!(t, DockTaskRef::BgJob(id) if id == jid))
        } else {
            None
        }
    }

    fn select_dock_task(
        &mut self,
        target: DockTaskRef,
        scroll_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.worker_scroll.set_offset(point(px(0.0), px(0.0)));
        self.worker_prompt_expanded = false;
        match target {
            DockTaskRef::Worker(wid) => {
                if self.inspecting_worker_id.as_deref() == Some(wid.as_str()) {
                    self.inspecting_worker_id = None;
                } else {
                    self.inspecting_worker_id = Some(wid);
                    self.inspecting_bg_job_id = None;
                }
            }
            DockTaskRef::BgJob(jid) => {
                if self.inspecting_bg_job_id.as_deref() == Some(jid.as_str()) {
                    self.inspecting_bg_job_id = None;
                } else {
                    self.inspecting_bg_job_id = Some(jid);
                    self.inspecting_worker_id = None;
                }
            }
        }
        if let Some(idx) = scroll_idx {
            self.workers_hscroll.scroll_to_item(idx);
        }
        cx.notify();
    }

    fn step_inspected_task(&mut self, delta: isize, cx: &mut Context<Self>) {
        let tasks = self.all_dock_tasks();
        if tasks.is_empty() {
            return;
        }
        let cur = self.inspected_task_index(&tasks).unwrap_or(0) as isize;
        let len = tasks.len() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        self.worker_scroll.set_offset(point(px(0.0), px(0.0)));
        self.worker_prompt_expanded = false;
        match &tasks[next] {
            DockTaskRef::Worker(wid) => {
                self.inspecting_worker_id = Some(wid.clone());
                self.inspecting_bg_job_id = None;
            }
            DockTaskRef::BgJob(jid) => {
                self.inspecting_bg_job_id = Some(jid.clone());
                self.inspecting_worker_id = None;
            }
        }
        self.workers_hscroll.scroll_to_item(next);
        cx.notify();
    }

    fn scroll_workers_rail_by(&mut self, delta_x: f32, cx: &mut Context<Self>) {
        let cur = self.workers_hscroll.offset();
        let max_x = f32::from(self.workers_hscroll.max_offset().x).abs();
        let next_x = (f32::from(cur.x) + delta_x).clamp(-max_x, 0.0);
        self.workers_hscroll.set_offset(point(px(next_x), cur.y));
        cx.notify();
    }

    /// Recessed Tasks & Subagents pane perched directly above the composer that opens upward
    /// with a 120Hz spring reveal.
    /// - No heavy top header bar (`Main` / `N running` removed).
    /// - Clean horizontal card row (side-by-side for 1–3 cards, horizontally scrollable with
    ///   vertical-wheel pan for longer histories).
    /// - Each subagent card shows status icon, title, compact `duration/tools` telemetry, and
    ///   the subagent's trimmed latest message.
    /// Calm, borderless single-row subagent chip strip perched cleanly above the composer
    /// (zero nested boxes, zero competing progress bars, active workers first on the LEFT).
    #[allow(clippy::too_many_arguments)]
    fn render_opening_tasks_pane(
        &self,
        tokens: &ThemeTokens,
        full_bleed_dock: bool,
        col_max_w: Option<f32>,
        _composer_bg: Hsla,
        _chassis_border: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let reduce_motion = cx.reduce_motion();
        let pane_key = self.pane_id.0.as_u128() as u64;
        let workers = &self.snapshot.subagents;
        let bg_jobs: Vec<&AgentToolCall> = self
            .snapshot
            .items
            .iter()
            .filter_map(|it| match it {
                AgentTranscriptItem::Tool(tc) if is_background_job_tool(tc) => Some(tc),
                _ => None,
            })
            .collect();

        let total = workers.len() + bg_jobs.len();
        let done_count = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Completed)
            .count();
        let failed_count = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Failed)
            .count();
        let running_count = workers
            .iter()
            .filter(|w| w.status == AgentToolStatus::Running)
            .count()
            + bg_jobs.len();

        let expanded = self.workers_dock_expanded;
        let hover_bg = tokens.hover_bg;
        let chip_idle_bg = translucent_theme_surface(tokens, 0.04, 0.52);
        let chip_hover_bg = translucent_theme_surface(tokens, 0.10, 0.68);
        let pulse_alpha = 0.50 + 0.45 * (self.anim_phase * 1.6).sin().abs();
        let theme_run_col = tokens.accent;
        let theme_ok_col = if is_dark {
            rgb_hex(0x22C55E)
        } else {
            rgb_hex(0x16A34A)
        };
        let theme_err_col = tokens.ansi_palette[1];

        enum EntryItem<'a> {
            Worker(&'a AgentSubagentWorker),
            BgJob(&'a AgentToolCall),
        }
        let mut all_entries: Vec<EntryItem<'_>> = Vec::with_capacity(total);
        // Active subagents & running background jobs first on the LEFT (newest active first),
        // followed by completed/failed subagents to the right.
        for w in workers
            .iter()
            .rev()
            .filter(|w| w.status == AgentToolStatus::Running)
        {
            all_entries.push(EntryItem::Worker(w));
        }
        for tc in bg_jobs.iter().rev() {
            all_entries.push(EntryItem::BgJob(tc));
        }
        for w in workers
            .iter()
            .rev()
            .filter(|w| w.status != AgentToolStatus::Running)
        {
            all_entries.push(EntryItem::Worker(w));
        }

        let status_tint = if running_count > 0 {
            theme_run_col
        } else if failed_count > 0 && done_count == 0 {
            theme_err_col
        } else {
            theme_ok_col
        };

        let mut chips: Vec<AnyElement> = Vec::with_capacity(total);
        if expanded {
            for (vis_idx, entry) in all_entries.iter().enumerate() {
                match entry {
                    EntryItem::Worker(w) => {
                        let inspected =
                            self.inspecting_worker_id.as_deref() == Some(w.id.as_str());
                        let is_running = w.status == AgentToolStatus::Running;
                        let is_failed = w.status == AgentToolStatus::Failed;
                        let dot_col = if is_failed {
                            theme_err_col
                        } else if is_running {
                            theme_run_col
                        } else {
                            theme_ok_col
                        };
                        let sel_t = spring_f32(
                            SharedString::from(format!("task-sel-w-{}", w.id)),
                            if inspected { 1.0 } else { 0.0 },
                            nav_spring(),
                            window,
                            cx,
                        )
                        .clamp(0.0, 1.0);
                        let enter_t = sample_enter(
                            SharedString::from(format!("task-in-w-{}", w.id)),
                            150,
                            window,
                            cx,
                        )
                        .clamp(0.0, 1.0);

                        let activity_hint: Option<String> = if is_running {
                            w.current_tool
                                .as_deref()
                                .map(|ct| {
                                    let args = w.current_tool_args.as_deref().unwrap_or("");
                                    let raw = if args.is_empty() {
                                        ct.to_string()
                                    } else {
                                        format!("{ct} {args}")
                                    };
                                    raw.chars().take(24).collect()
                                })
                                .or_else(|| {
                                    w.recent_tools.last().map(|rt| rt.tool.clone())
                                })
                                .or_else(|| (w.tool_count > 0).then(|| format!("{}t", w.tool_count)))
                        } else if w.tool_count > 0 {
                            Some(format!("{}t", w.tool_count))
                        } else {
                            None
                        };

                        let tip_msg = subagent_latest_message_trimmed(w);
                        let tooltip_text = if tip_msg.is_empty() {
                            format!("{} · {} tools", w.description, w.tool_count)
                        } else {
                            format!("{} — {tip_msg}", w.description)
                        };

                        let chip_bg = mix_hsla(
                            chip_idle_bg,
                            tokens.accent.opacity(if is_dark { 0.18 } else { 0.14 }),
                            sel_t,
                        );
                        let target = DockTaskRef::Worker(w.id.clone());

                        chips.push(
                            div()
                                .id(SharedString::from(format!("dock-subagent-{}", w.id)))
                                .cursor_pointer()
                                .flex_shrink_0()
                                .max_w(px(230.0))
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded_full()
                                .bg(chip_bg)
                                .when(!is_running && !is_failed, |d| {
                                    d.border_1().border_color(theme_ok_col.opacity(0.32))
                                })
                                .when(!inspected, |d| d.hover(move |s| s.bg(chip_hover_bg)))
                                .opacity(if reduce_motion {
                                    1.0
                                } else {
                                    0.35 + 0.65 * enter_t
                                })
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .tooltip(move |w, cx| {
                                    Tooltip::new(tooltip_text.clone()).build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_dock_task(target.clone(), Some(vis_idx), cx);
                                }))
                                .child(if is_running {
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(dot_col.opacity(pulse_alpha))
                                        .into_any_element()
                                } else {
                                    Icon::new(if is_failed {
                                        IconName::CircleX
                                    } else {
                                        IconName::Check
                                    })
                                    .size(px(10.5))
                                    .text_color(dot_col)
                                    .into_any_element()
                                })
                                .when(!is_running && !is_failed, |el| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_ok_col)
                                            .child("Done"),
                                    )
                                })
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .font_weight(if is_running || inspected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_running || inspected {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .child(w.description.clone()),
                                )
                                .when_some(activity_hint, |el, hint| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .truncate()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.8))
                                            .text_color(tokens.text_faint)
                                            .child(hint),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                    EntryItem::BgJob(tc) => {
                        let inspected =
                            self.inspecting_bg_job_id.as_deref() == Some(tc.call_id.as_str());
                        let sel_t = spring_f32(
                            SharedString::from(format!("task-sel-j-{}", tc.call_id)),
                            if inspected { 1.0 } else { 0.0 },
                            nav_spring(),
                            window,
                            cx,
                        )
                        .clamp(0.0, 1.0);
                        let chip_bg = mix_hsla(
                            chip_idle_bg,
                            tokens.accent.opacity(if is_dark { 0.18 } else { 0.14 }),
                            sel_t,
                        );
                        let target = DockTaskRef::BgJob(tc.call_id.clone());

                        chips.push(
                            div()
                                .id(SharedString::from(format!("dock-bgjob-{}", tc.call_id)))
                                .cursor_pointer()
                                .flex_shrink_0()
                                .max_w(px(210.0))
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded_full()
                                .bg(chip_bg)
                                .when(!inspected, |d| d.hover(move |s| s.bg(chip_hover_bg)))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_dock_task(target.clone(), Some(vis_idx), cx);
                                }))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(theme_run_col.opacity(pulse_alpha)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(tc.title.clone()),
                                )
                                .into_any_element(),
                        );
                    }
                }
            }
        }

        let all_done_clean = running_count == 0 && done_count > 0 && failed_count == 0;
        let summary_label = if running_count > 0 {
            format!("{running_count} active · {total}")
        } else if all_done_clean {
            format!("{done_count} Done")
        } else {
            format!("{done_count}/{total} done")
        };

        let toggle_chip = div()
            .id("dock-subagent-toggle")
            .cursor_pointer()
            .flex_shrink_0()
            .h(px(24.0))
            .px(px(8.0))
            .rounded_full()
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(5.0))
            .tooltip(move |w, cx| {
                Tooltip::new(if expanded {
                    "Hide subagents"
                } else {
                    "Show subagents"
                })
                .build(w, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.workers_dock_expanded = !this.workers_dock_expanded;
                cx.notify();
            }))
            .child(if all_done_clean {
                Icon::new(IconName::Check)
                    .size(px(10.5))
                    .text_color(theme_ok_col)
                    .into_any_element()
            } else {
                div()
                    .w(px(5.5))
                    .h(px(5.5))
                    .rounded_full()
                    .bg(if running_count > 0 {
                        status_tint.opacity(pulse_alpha)
                    } else {
                        status_tint
                    })
                    .into_any_element()
            })
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.2))
                    .when(all_done_clean, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .text_color(if all_done_clean {
                        theme_ok_col
                    } else {
                        tokens.text_faint
                    })
                    .child(summary_label),
            )
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronUp
                })
                .size(px(10.0))
                .text_color(tokens.text_faint),
            );

        let strip_row = div()
            .w_full()
            .pb(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .when(expanded, |row| {
                row.child(
                    div()
                        .id(("dock-hscroll", pane_key))
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .track_scroll(&self.workers_hscroll)
                        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                            let (dx, dy) = match ev.delta {
                                ScrollDelta::Lines(d) => (d.x * 28.0, d.y * 28.0),
                                ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
                            };
                            if dx.abs() < 0.5 && dy.abs() > 0.5 {
                                this.scroll_workers_rail_by(dy, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .flex()
                        .flex_row()
                        .flex_nowrap()
                        .items_center()
                        .gap(px(5.0))
                        .children(chips),
                )
            })
            .child(toggle_chip);

        if full_bleed_dock {
            div()
                .w_full()
                .px(px(22.0))
                .child(
                    div()
                        .w_full()
                        .when_some(col_max_w, |el, mw| el.max_w(px(mw)))
                        .mx_auto()
                        .child(strip_row),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .px(px(4.0))
                .child(strip_row)
                .into_any_element()
        }
    }

    // ── Dedicated Git Diff Pane Overlay ─────────────────────────────────────

    fn render_handoff_picker_overlay(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = translucent_theme_surface(tokens, 0.04, 0.94);
        let hover_bg = tokens.hover_bg;
        let agents = [
            AgentKind::Omp,
            AgentKind::ClaudeCode,
            AgentKind::Codex,
            AgentKind::Pi,
            AgentKind::Antigravity,
        ];
        div()
            .id("agent-handoff-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(Hsla::black().opacity((if is_dark { 0.35 } else { 0.20 }) * open_t))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlay = ActiveOverlay::None;
                cx.notify();
            }))
            .child(
                div()
                    .id("agent-handoff-card")
                    .w(px(340.0))
                    .p(px(14.0))
                    .rounded(px(13.0))
                    .bg(pop_bg)
                    .border_1()
                    .border_color(tokens.border_strong)
                    .shadow(popover_shadows(is_dark))
                    .opacity(open_t)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Hand off thread to agent"),
                            )
                            .child(
                                Button::new("handoff-close")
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
                            .text_size(px(11.2))
                            .text_color(tokens.text_muted)
                            .child("Opens a new tab pre-filled with a concise brief & touched files for review before sending."),
                    )
                    .children(agents.into_iter().map(|kind| {
                        div()
                            .id(SharedString::from(format!("handoff-agent-{}", kind.short_name())))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(7.5))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.emit_handoff_to_agent(kind, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(12.2))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .child(kind.display_name()),
                            )
                            .child(
                                Icon::new(IconName::ArrowRight)
                                    .size(px(12.0))
                                    .text_color(tokens.text_faint),
                            )
                    })),
            )
            .into_any_element()
    }

    // ── Master–Detail Model & Provider Picker (33% Providers / 66% Models) ───

    #[allow(clippy::too_many_arguments)]
    fn render_model_and_provider_popover(
        &self,
        model_opt: Option<&AgentConfigOption>,
        thinking_opt: Option<&AgentConfigOption>,
        active_model_raw: &str,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let border_subtle = tokens.border_subtle;
        let rail_bg = if is_dark {
            Hsla::white().opacity(0.022)
        } else {
            Hsla::black().opacity(0.022)
        };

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
        let active_effort_val = effort_choices
            .get(step_idx)
            .map(|(v, _)| v.clone())
            .unwrap_or_else(|| cur_think.clone());
        let (effort_fg, effort_bg) = thinking_effort_colors(&active_effort_val, tokens);
        let is_max_effort = active_effort_val.eq_ignore_ascii_case("xhigh")
            || active_effort_val.eq_ignore_ascii_case("max");

        let pane_key = self.pane_id.0.as_u128() as u64;
        let filter_key = self.selected_provider_filter.as_deref().unwrap_or("all");
        let list_enter_t = sample_enter(
            SharedString::from(format!("agent-mdl-list-{pane_key}-{filter_key}")),
            120,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let total_steps = effort_choices.len().max(2);
        let target_ratio = self
            .thinking_drag_ratio
            .unwrap_or_else(|| step_idx as f32 / (total_steps - 1) as f32);
        let visual_ratio = spring_f32(
            SharedString::from(format!("agent-think-slider-{pane_key}")),
            target_ratio,
            slider_spring(self.thinking_drag_ratio.is_some()),
            window,
            cx,
        );

        let raw_query = self.model_search_input.read(cx).value();
        let query = raw_query.trim().to_ascii_lowercase();
        let active_provider_filter = self.selected_provider_filter.as_deref();

        let model_cfg_id = model_opt
            .map(|o| o.id.clone())
            .unwrap_or_else(|| "model".to_string());
        let cur_model_val = model_opt
            .map(|o| o.current_value.as_str())
            .unwrap_or(active_model_raw);

        struct ModelRowInfo {
            value: String,
            name: String,
            prov_key: String,
            prov_name: String,
            prov_col: Hsla,
            ctx_label: Option<String>,
            active: bool,
        }

        let mut all_rows: Vec<ModelRowInfo> = Vec::new();
        // (prov_key -> (display_name, accent_color, total_count, owns_active_model))
        let mut provider_counts: BTreeMap<String, (String, Hsla, usize, bool)> =
            BTreeMap::new();

        if let Some(mo) = model_opt {
            for choice in &mo.options {
                let (pkey, pname, _pmono, pcol) = infer_provider_meta(&choice.value);
                let slug = choice
                    .value
                    .rsplit('/')
                    .next()
                    .unwrap_or(&choice.value);
                let is_active_model = choice.value == cur_model_val;
                let entry = provider_counts
                    .entry(pkey.clone())
                    .or_insert_with(|| (pname.clone(), pcol, 0, false));
                entry.2 += 1;
                if is_active_model {
                    entry.3 = true;
                }
                let ctx_label = self
                    .snapshot
                    .model_context_windows
                    .get(&choice.value)
                    .copied()
                    .or_else(|| self.snapshot.model_context_windows.get(slug).copied())
                    .filter(|&cw| cw > 0)
                    .map(format_tokens);
                all_rows.push(ModelRowInfo {
                    value: choice.value.clone(),
                    name: choice.name.clone(),
                    prov_key: pkey,
                    prov_name: pname,
                    prov_col: pcol,
                    ctx_label,
                    active: is_active_model,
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
        let filtered_count = filtered.len();

        let mut grouped: BTreeMap<String, Vec<ModelRowInfo>> = BTreeMap::new();
        for m in filtered {
            grouped.entry(m.prov_name.clone()).or_default().push(m);
        }
        let show_group_headers = grouped.len() > 1;
        let show_row_icons = active_provider_filter.is_none();

        let mut grouped_sections: Vec<AnyElement> = Vec::with_capacity(grouped.len());
        for (prov_title, rows) in grouped {
            let mut row_els: Vec<AnyElement> = Vec::with_capacity(rows.len());
            for m in rows {
                let cid = model_cfg_id.clone();
                let val = m.value.clone();
                let tip_val = m.value.clone();
                let selected = m.active;
                let accent_dot = m.prov_col;
                row_els.push(
                    div()
                        .id(SharedString::from(format!("mdl-{}", m.value)))
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .when(selected, |d| d.bg(row_selected))
                        .hover(move |s| s.bg(if selected { row_selected } else { row_hover }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .tooltip(move |w, cx| Tooltip::new(tip_val.clone()).build(w, cx))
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
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(if show_row_icons {
                                            render_provider_svg(&m.prov_key, 12.5, accent_dot)
                                        } else {
                                            div()
                                                .w(px(5.5))
                                                .h(px(5.5))
                                                .rounded_full()
                                                .bg(if selected {
                                                    accent_dot
                                                } else {
                                                    accent_dot.opacity(0.45)
                                                })
                                                .into_any_element()
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.2))
                                        .font_weight(if selected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(tokens.text)
                                        .child(m.name),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .when_some(m.ctx_label, |el, cw| {
                                    el.child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.2))
                                            .text_color(tokens.text_faint)
                                            .child(cw),
                                    )
                                })
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(selected, |r| {
                                            r.child(
                                                Icon::new(IconName::Check)
                                                    .size(px(12.5))
                                                    .text_color(tokens.accent),
                                            )
                                        }),
                                ),
                        )
                        .into_any_element(),
                );
            }
            grouped_sections.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .when(show_group_headers, |el| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .pt(px(6.0))
                                .pb(px(2.5))
                                .text_size(px(9.8))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text_faint)
                                .child(prov_title.to_uppercase()),
                        )
                    })
                    .children(row_els)
                    .into_any_element(),
            );
        }
        let grouped_empty = grouped_sections.is_empty();

        let all_active = active_provider_filter.is_none();
        let selected_prov_header = active_provider_filter.and_then(|pf| {
            provider_counts
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(pf))
                .map(|(k, (name, col, count, _))| (k.clone(), name.clone(), *col, *count))
        });

        // Bounds tracker & drag/click closures for the colored animated thinking slider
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

        let click_choices = effort_choices.clone();
        let drag_choices = effort_choices.clone();
        let click_tid = think_id.clone();
        let drag_tid = think_id.clone();

        let card = div()
            .id("agent-model-provider-popover")
            .w(px(520.0))
            .rounded(px(12.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Subtle animated translucent theme gradient rim inset cleanly inside rounded corners
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .child(render_animated_theme_gradient_line(
                        self.anim_phase,
                        tokens,
                        1.5,
                        0.78,
                        cx.reduce_motion(),
                    )),
            )
            // 1. Clean top search bar
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.model_search_input)
                                .xsmall()
                                .appearance(false)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .size(px(12.5))
                                        .text_color(tokens.text_faint),
                                ),
                        ),
                    )
                    .when(!query.is_empty(), |el| {
                        el.child(
                            Button::new("mdl-search-clear")
                                .icon(IconName::X)
                                .ghost()
                                .xsmall()
                                .accessibility_label("Clear model search")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.model_search_input
                                        .update(cx, |st, cx| st.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .when(total_models > 0, |el| {
                        el.child(
                            div()
                                .px(px(6.5))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(rail_bg)
                                .border_1()
                                .border_color(border_subtle)
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(if filtered_count == total_models {
                                    format!("{total_models}")
                                } else {
                                    format!("{filtered_count}/{total_models}")
                                }),
                        )
                    }),
            )
            // 2. Two-column 33% Providers (left) / 66% Models (right) split
            .child(
                div()
                    .w_full()
                    .h(px(248.0))
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    // Left 33%: vertically scrollable Providers rail
                    .child(
                        div()
                            .w(relative(0.33))
                            .min_w(px(156.0))
                            .h_full()
                            .bg(rail_bg)
                            .border_r_1()
                            .border_color(border_subtle)
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("agent-provider-list-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .p(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("prov-rail-all")
                                            .h(px(30.0))
                                            .px(px(8.0))
                                            .rounded(px(7.0))
                                            .when(all_active, |d| d.bg(row_selected))
                                            .hover(move |s| {
                                                s.bg(if all_active {
                                                    row_selected
                                                } else {
                                                    row_hover
                                                })
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.selected_provider_filter = None;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        div()
                                                            .w(px(2.5))
                                                            .h(px(13.0))
                                                            .rounded_full()
                                                            .bg(if all_active {
                                                                tokens.accent
                                                            } else {
                                                                Hsla::transparent_black()
                                                            }),
                                                    )
                                                    .child(
                                                        Icon::new(IconName::LayoutDashboard)
                                                            .size(px(12.0))
                                                            .text_color(if all_active {
                                                                tokens.text
                                                            } else {
                                                                tokens.text_muted
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(11.6))
                                                            .font_weight(if all_active {
                                                                FontWeight::MEDIUM
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .text_color(if all_active {
                                                                tokens.text
                                                            } else {
                                                                tokens.text_muted
                                                            })
                                                            .child("All Providers"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.text_faint)
                                                    .child(format!("{total_models}")),
                                            ),
                                    )
                                    .children(provider_counts.into_iter().map(
                                        |(pkey, (pname, pcol, count, owns_active))| {
                                            let active = active_provider_filter
                                                .is_some_and(|pf| pf.eq_ignore_ascii_case(&pkey));
                                            let pk_click = pkey.clone();
                                            div()
                                                .id(SharedString::from(format!("prov-rail-{pkey}")))
                                                .h(px(30.0))
                                                .px(px(8.0))
                                                .rounded(px(7.0))
                                                .when(active, |d| d.bg(row_selected))
                                                .hover(move |s| {
                                                    s.bg(if active {
                                                        row_selected
                                                    } else {
                                                        row_hover
                                                    })
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_provider_filter = if this
                                                        .selected_provider_filter
                                                        .as_deref()
                                                        .is_some_and(|cur| {
                                                            cur.eq_ignore_ascii_case(&pk_click)
                                                        }) {
                                                        None
                                                    } else {
                                                        Some(pk_click.clone())
                                                    };
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .child(
                                                            div()
                                                                .w(px(2.5))
                                                                .h(px(13.0))
                                                                .rounded_full()
                                                                .bg(if active {
                                                                    pcol
                                                                } else {
                                                                    Hsla::transparent_black()
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(14.0))
                                                                .flex_shrink_0()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(render_provider_svg(
                                                                    &pkey, 12.5, pcol,
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(11.6))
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
                                                                .child(pname),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.5))
                                                        .when(owns_active, |el| {
                                                            el.child(
                                                                div()
                                                                    .w(px(5.0))
                                                                    .h(px(5.0))
                                                                    .rounded_full()
                                                                    .bg(pcol),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .font_family(tokens.ui_mono.clone())
                                                                .text_size(px(10.0))
                                                                .text_color(tokens.text_faint)
                                                                .child(format!("{count}")),
                                                        ),
                                                )
                                        },
                                    )),
                            ),
                    )
                    // Right 66%: vertically scrollable Models list
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .when_some(selected_prov_header, |el, (pk, pname, pcol, count)| {
                                el.child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .border_b_1()
                                        .border_color(border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.5))
                                                .child(render_provider_svg(&pk, 12.5, pcol))
                                                .child(
                                                    div()
                                                        .text_size(px(11.4))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(tokens.text)
                                                        .child(pname),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child(format!(
                                                    "{count} model{}",
                                                    if count == 1 { "" } else { "s" }
                                                )),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("agent-model-list-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .p(px(6.0))
                                    .opacity(list_enter_t)
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .when(model_opt.is_none(), |el| {
                                        el.child(
                                            div()
                                                .py(px(28.0))
                                                .px(px(10.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.4))
                                                .text_color(tokens.text_muted)
                                                .child(format!(
                                                    "Loading models from {}…",
                                                    self.agent_kind.display_name()
                                                )),
                                        )
                                    })
                                    .when(model_opt.is_some() && grouped_empty, |el| {
                                        el.child(
                                            div()
                                                .py(px(28.0))
                                                .px(px(10.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.4))
                                                .text_color(tokens.text_muted)
                                                .child("No matching models."),
                                        )
                                    })
                                    .children(grouped_sections),
                            ),
                    ),
            )
            // 3. Colored Animated Thinking Effort Slider
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(9.0))
                    .pb(px(8.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .bg(effort_fg.opacity(if is_dark { 0.035 } else { 0.03 }))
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
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(if is_max_effort {
                                            IconName::Flame
                                        } else {
                                            IconName::Zap
                                        })
                                        .size(px(12.5))
                                        .text_color(effort_fg),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .child("Thinking Effort"),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(7.5))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(effort_bg)
                                    .border_1()
                                    .border_color(effort_fg.opacity(0.45))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.4))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(effort_fg)
                                    .child(active_effort_val.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("agent-thinking-effort-slider")
                            .relative()
                            .w_full()
                            .h(px(34.0))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    let (ox, w) = bounds_click.get();
                                    if w > 1.0 && !click_choices.is_empty() {
                                        let ratio = effort_slider_ratio_from_x(
                                            f32::from(ev.position.x),
                                            ox,
                                            w,
                                        );
                                        this.thinking_drag_ratio = None;
                                        let idx =
                                            effort_index_for_ratio(ratio, click_choices.len());
                                        if let Some((val, _)) = click_choices.get(idx) {
                                            this.apply_thinking_level(&click_tid, val, cx);
                                        }
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .on_drag(ThinkingSliderDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                            .on_drag_move::<ThinkingSliderDrag>(cx.listener(
                                move |this, ev: &DragMoveEvent<ThinkingSliderDrag>, _, cx| {
                                    if drag_choices.is_empty() {
                                        return;
                                    }
                                    let ratio = effort_slider_ratio_from_x(
                                        f32::from(ev.event.position.x),
                                        f32::from(ev.bounds.origin.x),
                                        f32::from(ev.bounds.size.width),
                                    );
                                    this.thinking_drag_ratio = Some(ratio);
                                    let idx = effort_index_for_ratio(ratio, drag_choices.len());
                                    if let Some((val, _)) = drag_choices.get(idx) {
                                        this.apply_thinking_level(&drag_tid, val, cx);
                                    } else {
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_drop::<ThinkingSliderDrag>(cx.listener(|this, _, _, cx| {
                                this.thinking_drag_ratio = None;
                                cx.notify();
                            }))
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
                                total_steps,
                                visual_ratio,
                                self.thinking_drag_ratio.is_some(),
                                &active_effort_val,
                                self.anim_phase,
                                tokens,
                                cx.reduce_motion(),
                            )),
                    )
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
                                let (step_fg, _) = thinking_effort_colors(&val, tokens);
                                let label = short_effort_label(&val);
                                div()
                                    .id(("effort-step-lbl", i))
                                    .cursor_pointer()
                                    .px(px(4.5))
                                    .py(px(1.5))
                                    .rounded(px(4.5))
                                    .hover(move |s| s.bg(row_hover))
                                    .text_size(px(10.4))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active {
                                        step_fg
                                    } else {
                                        tokens.text_faint
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thinking_drag_ratio = None;
                                        this.apply_thinking_level(&tid, &v_click, cx);
                                    }))
                                    .child(label)
                            })),
                    ),
            )
            // 4. Quiet footer
            .child(
                div()
                    .px(px(11.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child(if total_models > 0 {
                                format!(
                                    "{} · {} model{}",
                                    self.agent_kind.display_name(),
                                    total_models,
                                    if total_models == 1 { "" } else { "s" }
                                )
                            } else {
                                self.agent_kind.display_name().to_string()
                            }),
                    )
                    .child(
                        div()
                            .id("mdl-pop-open-settings")
                            .h(px(21.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(row_hover))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.6))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.emit(AgentPaneEvent::OpenAgentSettings);
                                cx.notify();
                            }))
                            .child("Manage Providers")
                            .child(Icon::new(IconName::ArrowRight).size(px(10.0))),
                    ),
            );

        self.render_anchored_popover(
            &self.popover_anchors.model_trigger,
            520.0,
            440.0,
            hero_mode,
            open_t,
            card,
            cx,
        )
    }

    /// Reworked Context Window Telemetry Card: hero percentage + headroom readout,
    /// segmented proportional bar with auto-compaction threshold marker, aligned
    /// category breakdown table, and compact session I/O strip.
    fn render_context_breakdown_popover(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let u = &self.snapshot.usage;
        let ratio = u.context_ratio();
        let (comp_en, comp_pct, comp_res) = self.omp_compaction_cfg;
        let breakdown = compute_context_breakdown(&self.snapshot, comp_en, comp_pct, comp_res);
        let border_subtle = tokens.border_subtle;
        let row_hover = tokens.hover_bg;
        let recessed_bg = if is_dark {
            Hsla::white().opacity(0.025)
        } else {
            Hsla::black().opacity(0.024)
        };

        let slice_color = |role: ContextSliceRole| -> Hsla {
            match role {
                ContextSliceRole::SystemAndCache => rgb_hex(0x38BDF8),
                ContextSliceRole::Conversation => rgb_hex(0x4ADE80),
                ContextSliceRole::Reasoning => rgb_hex(0xC084FC),
                ContextSliceRole::Tools => rgb_hex(0xF59E0B),
                ContextSliceRole::CompactionReserve => rgb_hex(0xFB7185).opacity(0.80),
                ContextSliceRole::FreeSpace => {
                    if is_dark {
                        Hsla::white().opacity(0.14)
                    } else {
                        Hsla::black().opacity(0.14)
                    }
                }
            }
        };

        let active_slices: Vec<_> = breakdown
            .slices
            .iter()
            .filter(|s| s.role != ContextSliceRole::FreeSpace && s.tokens > 0)
            .collect();
        let active_len = active_slices.len();
        let bar_segments: Vec<AnyElement> = active_slices
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let frac = (s.percent / 100.0).clamp(0.008, 1.0);
                let tip = format!(
                    "{}: {} ({:.1}%)",
                    s.label,
                    format_tokens(s.tokens),
                    s.percent
                );
                div()
                    .id(("ctx-bar-seg", i))
                    .h_full()
                    .w(relative(frac))
                    .bg(slice_color(s.role))
                    .when(i + 1 < active_len, |d| {
                        d.border_r_1().border_color(pop_bg.opacity(0.85))
                    })
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .into_any_element()
            })
            .collect();

        let status_col = if ratio >= 0.88 {
            rgb_hex(0xF27983)
        } else if ratio >= 0.68 {
            rgb_hex(0xE8B968)
        } else {
            tokens.text
        };

        let (headroom_text, headroom_col) = match (
            breakdown.tokens_before_auto_compact,
            breakdown.auto_compact_label.as_ref(),
        ) {
            (Some(0), Some(lbl)) => (
                format!("Compacting at {lbl}"),
                rgb_hex(0xF27983),
            ),
            (Some(left), Some(lbl)) => {
                let tight = left < breakdown.context_window / 10;
                (
                    format!("{} left · @{lbl}", format_tokens(left)),
                    if tight {
                        rgb_hex(0xE8B968)
                    } else {
                        tokens.text_muted
                    },
                )
            }
            _ => ("Auto-compact off".to_string(), tokens.text_faint),
        };

        let threshold_frac = if comp_en {
            let pct_cap = ((breakdown.context_window as u128)
                * (comp_pct.clamp(10, 98) as u128)
                / 100) as u64;
            let reserve_cap = breakdown.context_window.saturating_sub(comp_res as u64);
            let trigger = pct_cap.min(reserve_cap).max(1);
            Some(
                (trigger as f32 / breakdown.context_window.max(1) as f32).clamp(0.05, 0.98),
            )
        } else {
            None
        };

        let subagent_tokens: u64 = self.snapshot.subagents.iter().map(|w| w.tokens).sum();
        let mut telemetry_cells: Vec<(&'static str, String, Hsla)> = Vec::new();
        if u.input_tokens > 0 || u.output_tokens > 0 {
            telemetry_cells.push(("INPUT", format_tokens(u.input_tokens), tokens.text));
            telemetry_cells.push(("OUTPUT", format_tokens(u.output_tokens), tokens.text));
        }
        if u.cache_read_tokens > 0 {
            telemetry_cells.push((
                "CACHED",
                format_tokens(u.cache_read_tokens),
                rgb_hex(0x38BDF8),
            ));
        }
        if subagent_tokens > 0 {
            telemetry_cells.push((
                "SUBAGENTS",
                format_tokens(subagent_tokens),
                rgb_hex(0xC084FC),
            ));
        }
        if u.cost_usd > 0.0 {
            telemetry_cells.push((
                "COST",
                format!("${:.4}", u.cost_usd),
                rgb_hex(0x8AC5BD),
            ));
        }

        let col_max_w = cx
            .global::<AppThemeState>()
            .settings
            .agent_transcript_width
            .max_width_px();
        let card = div()
            .id("agent-context-popover")
            .w(px(372.0))
            .rounded(px(12.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // 1. Hero utilization readout + segmented bar with compaction threshold marker
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(11.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap(px(7.0))
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(20.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(status_col)
                                                    .child(format_context_percent(u)),
                                            )
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(11.2))
                                                    .text_color(tokens.text_muted)
                                                    .child(format!(
                                                        "{} / {}",
                                                        format_tokens(breakdown.used_tokens),
                                                        format_tokens(breakdown.context_window),
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .child("Context Window"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .px(px(7.5))
                                            .py(px(3.0))
                                            .rounded(px(6.0))
                                            .bg(recessed_bg)
                                            .border_1()
                                            .border_color(border_subtle)
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(headroom_col)
                                            .child(headroom_text),
                                    )
                                    .child(
                                        Button::new("ctx-pop-close")
                                            .icon(IconName::X)
                                            .ghost()
                                            .xsmall()
                                            .accessibility_label("Close context breakdown")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.overlay = ActiveOverlay::None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // Segmented proportional bar + vertical auto-compaction tick
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(10.0))
                            .rounded(px(5.0))
                            .bg(if is_dark {
                                Hsla::white().opacity(0.075)
                            } else {
                                Hsla::black().opacity(0.075)
                            })
                            .border_1()
                            .border_color(border_subtle)
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .children(bar_segments)
                            .when_some(threshold_frac, |el, tf| {
                                let tick_tip = format!(
                                    "Auto-compaction threshold ({comp_pct}%)"
                                );
                                el.child(
                                    div()
                                        .id("ctx-compact-tick")
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(tf))
                                        .w(px(2.0))
                                        .bg(if is_dark {
                                            Hsla::white().opacity(0.75)
                                        } else {
                                            Hsla::black().opacity(0.65)
                                        })
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(tick_tip.clone()).build(w, cx)
                                        }),
                                )
                            }),
                    ),
            )
            // 2. Aligned category breakdown table
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .children(breakdown.slices.iter().enumerate().map(|(i, s)| {
                        let is_free = s.role == ContextSliceRole::FreeSpace;
                        let pct_txt = if s.percent > 0.0 && s.percent < 1.0 {
                            format!("{:.1}%", s.percent)
                        } else {
                            format!("{:.0}%", s.percent)
                        };
                        div()
                            .id(("ctx-slice-row", i))
                            .h(px(24.0))
                            .px(px(6.0))
                            .rounded(px(5.5))
                            .hover(move |st| st.bg(row_hover))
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
                                    .gap(px(7.5))
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded(px(2.5))
                                            .flex_shrink_0()
                                            .bg(slice_color(s.role)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.4))
                                            .font_weight(if is_free {
                                                FontWeight::NORMAL
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if is_free {
                                                tokens.text_faint
                                            } else {
                                                tokens.text
                                            })
                                            .child(s.label.clone()),
                                    )
                                    .when_some(s.detail.clone(), |el, det| {
                                        el.child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.2))
                                                .text_color(tokens.text_faint)
                                                .child(det),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .font_family(tokens.ui_mono.clone())
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .flex()
                                            .justify_end()
                                            .text_size(px(11.0))
                                            .text_color(if is_free {
                                                tokens.text_faint
                                            } else {
                                                tokens.text
                                            })
                                            .child(format_tokens(s.tokens)),
                                    )
                                    .child(
                                        div()
                                            .w(px(36.0))
                                            .flex()
                                            .justify_end()
                                            .text_size(px(10.4))
                                            .text_color(tokens.text_faint)
                                            .child(pct_txt),
                                    ),
                            )
                    })),
            )
            // 3. Compact session telemetry strip (Input / Output / Cached / Subagents / Cost)
            .when(!telemetry_cells.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .border_t_1()
                        .border_color(border_subtle)
                        .bg(recessed_bg)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .children(telemetry_cells.into_iter().map(|(label, value, col)| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.5))
                                .child(
                                    div()
                                        .text_size(px(9.2))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text_faint)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.2))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(col)
                                        .child(value),
                                )
                        })),
                )
            })
            // 4. Quiet action footer
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_t_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("ctx-compact-now")
                            .h(px(24.0))
                            .px(px(9.0))
                            .rounded(px(6.0))
                            .bg(recessed_bg)
                            .border_1()
                            .border_color(border_subtle)
                            .hover(move |s| s.bg(row_hover))
                            .flex()
                            .items_center()
                            .gap(px(5.5))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                this.send_prompt_text("/compact", cx);
                            }))
                            .child(Icon::new(IconName::Minimize2).size(px(11.0)))
                            .child("Compact")
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(9.8))
                                    .text_color(tokens.text_faint)
                                    .child("/compact"),
                            ),
                    )
                    .child(
                        div()
                            .id("ctx-open-settings")
                            .h(px(24.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .hover(move |s| s.bg(row_hover))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.8))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::None;
                                cx.emit(AgentPaneEvent::OpenAgentSettings);
                                cx.notify();
                            }))
                            .child("Settings")
                            .child(Icon::new(IconName::ArrowRight).size(px(10.0))),
                    ),
            );

        div()
            .absolute()
            .bottom(px(112.0 - (1.0 - open_t) * 8.0))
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
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.86);
        let capped_len = commands.len().min(80);
        let visible_count = capped_len.clamp(1, 9);
        let pop_h = (visible_count as f32 * 30.0 + 14.0).min(284.0);
        let slide = (1.0 - open_t) * 6.0;
        let selected_idx = if capped_len == 0 {
            0
        } else {
            self.slash_selected_idx.min(capped_len - 1)
        };
        let active_bg = tokens.active_bg;
        div()
            .id("agent-slash-popover")
            .absolute()
            .left_0()
            .when(hero_mode, |d| d.top(px(110.0 + slide)))
            .when(!hero_mode, |d| d.bottom(px(108.0 - slide)))
            .opacity(open_t)
            .w(px(440.0))
            .h(px(pop_h))
            .rounded(px(12.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("agent-slash-popover-scroll")
                    .track_scroll(&self.slash_popover_scroll)
                    .size_full()
                    .overflow_y_scrollbar()
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(commands.iter().take(80).enumerate().map(|(idx, cmd)| {
                        let slash_line = format!("/{}", cmd.name);
                        let is_skill = cmd.name.starts_with("skill:");
                        let is_skill_root = cmd.name.eq_ignore_ascii_case("skill");
                        let is_bash_root = cmd.name.eq_ignore_ascii_case("bash");
                        let local_action = parse_local_slash_command(&slash_line);
                        let fill_cmd = if is_skill_root {
                            "/skill:".to_string()
                        } else if is_bash_root {
                            "!".to_string()
                        } else {
                            format!("/{} ", cmd.name)
                        };
                        let is_local = local_action.is_some();
                        let is_selected = idx == selected_idx;
                        div()
                            .id(SharedString::from(format!("slash-{idx}-{}", cmd.name)))
                            .cursor_pointer()
                            .h(px(28.0))
                            .flex_none()
                            .px(px(9.0))
                            .rounded(px(7.0))
                            .when(is_selected, |s| s.bg(active_bg))
                            .when(!is_selected, |s| {
                                s.hover(|h| {
                                    h.bg(if tokens.is_dark {
                                        Hsla::white().opacity(0.08)
                                    } else {
                                        Hsla::black().opacity(0.06)
                                    })
                                })
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.slash_selected_idx = 0;
                                this.slash_cycle_query = None;
                                if is_skill_root || is_bash_root {
                                    this.composer.update(cx, |st, cx| {
                                        st.set_value(fill_cmd.clone(), window, cx);
                                    });
                                    let fh = this.composer.read(cx).focus_handle(cx);
                                    window.focus(&fh, cx);
                                    cx.notify();
                                } else if let Some(action) = local_action.clone() {
                                    this.composer
                                        .update(cx, |st, cx| st.set_value("", window, cx));
                                    this.execute_local_slash_action(action, window, cx);
                                } else {
                                    this.composer.update(cx, |st, cx| {
                                        st.set_value(fill_cmd.clone(), window, cx);
                                    });
                                    let fh = this.composer.read(cx).focus_handle(cx);
                                    window.focus(&fh, cx);
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_skill {
                                        rgb_hex(0x6EE7B7)
                                    } else if is_local {
                                        tokens.accent
                                    } else {
                                        rgb_hex(0x8AC5BD)
                                    })
                                    .child(slash_line),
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
                            .when(is_skill, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(rgb_hex(0x6EE7B7).opacity(0.14))
                                        .text_size(px(9.5))
                                        .text_color(rgb_hex(0x6EE7B7))
                                        .child("Skill"),
                                )
                            })
                            .when(!is_skill && is_local, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(tokens.accent.opacity(0.14))
                                        .text_size(px(9.5))
                                        .text_color(tokens.accent)
                                        .child("TermEmu"),
                                )
                            })
                    })),
            )
            .into_any_element()
    }

    // ── Floating Coding Agent Switcher Popover ──────────────────────────────

    fn render_agent_switcher_popover(
        &self,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let active_kind = self.agent_kind;
        let settings = cx.global::<AppThemeState>().settings.clone();

        let mut rows = Vec::with_capacity(AgentKind::ALL.len());
        for &kind in AgentKind::ALL {
            let selected = kind == active_kind;
            let installed =
                resolve_agent_binary(kind, settings.agent_binary_override(kind)).is_some();
            let accent = rgb_hex(kind.accent_hex());
            let proto = kind.protocol_label();
            let cli_cmd = kind.cli_binary_name();
            rows.push(
                div()
                    .id(SharedString::from(format!(
                        "agent-switch-opt-{}",
                        kind.short_name()
                    )))
                    .mx(px(5.0))
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(row_selected))
                    .hover(move |s| s.bg(if selected { row_selected } else { row_hover }))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switch_agent_kind(kind, cx);
                    }))
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(6.0))
                            .bg(accent.opacity(if selected { 0.18 } else { 0.10 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(render_provider_svg(kind.brand_icon_key(), 13.0, accent)),
                    )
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
                                            .text_size(px(12.2))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .child(kind.display_name()),
                                    )
                                    .child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(tokens.hover_bg)
                                            .text_size(px(9.5))
                                            .text_color(tokens.text_faint)
                                            .child(proto),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if installed {
                                        tokens.text_muted
                                    } else {
                                        tokens.text_faint
                                    })
                                    .child(if installed {
                                        format!("`{cli_cmd}` ready")
                                    } else {
                                        format!("`{cli_cmd}` not found on PATH")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(
                                if installed {
                                    rgb_hex(0x5EB878)
                                } else {
                                    tokens.text_faint.opacity(0.45)
                                },
                            ))
                            .when(selected, |el| {
                                el.child(
                                    Icon::new(IconName::Check)
                                        .size(px(13.5))
                                        .text_color(tokens.text),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }

        let card = div()
            .id("agent-switcher-popover-card")
            .w(px(276.0))
            .rounded(px(11.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .shadow_md()
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(12.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_faint)
                            .child("CODING AGENT"),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(tokens.text_faint)
                            .child("Same visual surface"),
                    ),
            )
            .children(rows)
            .child(
                div()
                    .mt(px(4.0))
                    .pt(px(6.0))
                    .px(px(12.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.2))
                            .text_color(tokens.text_faint)
                            .child("Or type `claude`, `agy`, `codex`, `pi`, `omp`"),
                    ),
            );

        self.render_anchored_popover(
            &self.popover_anchors.agent_trigger,
            276.0,
            310.0,
            hero_mode,
            open_t,
            card,
            cx,
        )
    }

    // ── Floating Searchable Session History Drawer ───────────────────────────

    fn render_history_drawer(
        &self,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let filtered = self.filtered_history_sessions(cx);
        let cur_sid = self.session_id();
        let now_ms = now_unix_ms();
        let only_ws = self.history_this_workspace_only;
        let selected_idx = if filtered.is_empty() {
            0
        } else {
            self.history_selected_idx.min(filtered.len() - 1)
        };
        let is_non_omp = self.agent_kind != AgentKind::Omp;

        let list_content: AnyElement = if self.history_loading && filtered.is_empty() {
            div()
                .w_full()
                .py(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(tokens.text_faint)
                .child("Loading sessions…")
                .into_any_element()
        } else if filtered.is_empty() {
            div()
                .w_full()
                .py(px(32.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .child(
                    Icon::new(IconName::Clock)
                        .size(px(18.0))
                        .text_color(tokens.text_faint.opacity(0.65)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child("No matching sessions"),
                )
                .when(only_ws, |d| {
                    d.child(
                        div()
                            .id("hist-empty-show-all")
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(tokens.accent)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_this_workspace_only = false;
                                this.history_selected_idx = 0;
                                cx.notify();
                            }))
                            .child("Show all workspaces"),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("agent-history-list-scroll")
                .track_scroll(&self.history_scroll)
                .max_h(px(340.0))
                .overflow_y_scrollbar()
                .px(px(6.0))
                .py(px(4.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(filtered.into_iter().enumerate().map(|(idx, summary)| {
                    let sid = summary.session_id.clone();
                    let is_active = cur_sid.as_deref() == Some(sid.as_str());
                    let is_selected = idx == selected_idx;
                    let title = summary.display_title();
                    let ws_lbl = summary.workspace_label();
                    let model_short = summary
                        .model
                        .as_deref()
                        .map(shorten_model_label)
                        .filter(|s| !s.is_empty());
                    let rel = format_relative_time(summary.updated_at_ms, now_ms);
                    let turns = if summary.user_turns == 1 {
                        "1 turn".to_string()
                    } else {
                        format!("{} turns", summary.user_turns)
                    };
                    let resume_summary = summary.clone();
                    let split_cwd = if summary.cwd.is_dir() {
                        summary.cwd.clone()
                    } else {
                        self.cwd.clone()
                    };
                    let split_sid = sid.clone();
                    div()
                        .id(SharedString::from(format!("hist-sess-{sid}")))
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(is_selected, |d| d.bg(active_bg))
                        .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.resume_history_session(resume_summary.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.5))
                                                .font_weight(if is_active || is_selected {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(tokens.text)
                                                .child(title),
                                        )
                                        .when(is_active, |d| {
                                            d.child(
                                                div()
                                                    .flex_none()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(tokens.accent.opacity(0.18))
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.accent)
                                                    .child("Active"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .text_size(px(10.8))
                                        .text_color(tokens.text_faint)
                                        .child(ws_lbl)
                                        .when_some(model_short, |d, m| {
                                            d.child("·").child(m)
                                        })
                                        .child("·")
                                        .child(turns)
                                        .child("·")
                                        .child(rel),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("hist-split-{sid}")))
                                .icon(IconName::Columns2)
                                .ghost()
                                .xsmall()
                                .accessibility_label("Open session in split pane")
                                .tooltip("Open in new split pane")
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.overlay = ActiveOverlay::None;
                                    cx.emit(AgentPaneEvent::OpenHistoryInSplit {
                                        agent: AgentKind::Omp,
                                        cwd: split_cwd.clone(),
                                        session_id: split_sid.clone(),
                                    });
                                    cx.notify();
                                })),
                        )
                }))
                .into_any_element()
        };

        let card = div()
            .id("agent-history-drawer-card")
            .w_full()
            .max_w(px(560.0))
            .rounded(px(14.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(12.0))
                    .py(px(9.0))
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
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::Clock)
                                    .size(px(13.5))
                                    .text_color(tokens.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Session History"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new("hist-refresh-btn")
                                    .icon(IconName::RotateCw)
                                    .ghost()
                                    .xsmall()
                                    .accessibility_label("Refresh session history")
                                    .tooltip("Refresh sessions")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_history_sessions(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("hist-close-btn")
                                    .icon(IconName::X)
                                    .ghost()
                                    .xsmall()
                                    .accessibility_label("Close session history")
                                    .tooltip("Close (Esc)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.overlay = ActiveOverlay::None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(tokens.border_subtle.opacity(0.75))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.history_search_input).xsmall()))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .bg(if is_dark {
                                Hsla::white().opacity(0.05)
                            } else {
                                Hsla::black().opacity(0.04)
                            })
                            .child(
                                div()
                                    .id("hist-scope-ws")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .when(only_ws, |d| d.bg(active_bg))
                                    .text_size(px(11.0))
                                    .text_color(if only_ws {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.history_this_workspace_only = true;
                                        this.history_selected_idx = 0;
                                        this.history_scroll.scroll_to_item(0);
                                        cx.notify();
                                    }))
                                    .child("This workspace"),
                            )
                            .child(
                                div()
                                    .id("hist-scope-all")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .when(!only_ws, |d| d.bg(active_bg))
                                    .text_size(px(11.0))
                                    .text_color(if !only_ws {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.history_this_workspace_only = false;
                                        this.history_selected_idx = 0;
                                        this.history_scroll.scroll_to_item(0);
                                        cx.notify();
                                    }))
                                    .child("All"),
                            ),
                    ),
            )
            .when(is_non_omp, |d| {
                d.child(
                    div()
                        .px(px(12.0))
                        .py(px(5.0))
                        .bg(tokens.accent.opacity(0.08))
                        .border_b_1()
                        .border_color(tokens.border_subtle.opacity(0.6))
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child("Showing OMP sessions. Selecting one opens it in a new OMP split pane."),
                )
            })
            .child(list_content)
            .child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(tokens.border_subtle.opacity(0.75))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.5))
                    .text_color(tokens.text_faint)
                    .child("↑↓ Navigate · ↵ Resume · ⎋ Close")
                    .child("Click split icon to open side-by-side"),
            );

        div()
            .id("agent-history-overlay-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .px(px(20.0))
            .pt(px(54.0 - (1.0 - open_t) * 8.0))
            .opacity(open_t)
            .flex()
            .items_start()
            .justify_center()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.overlay = ActiveOverlay::None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(card)
            .into_any_element()
    }
    // ── Floating Permissions & Sandbox Popover ──────────────────────────────

    fn render_sandbox_popover(
        &self,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let cur_perm = self.permission_mode;
        let cur_sb = self.sandbox_mode;
        let cur_net = self.sandbox_network_access;
        let os_supported = is_os_sandbox_supported();

        let render_option_row = |id: SharedString,
                                 icon: IconName,
                                 title: &'static str,
                                 subtitle: &'static str,
                                 selected: bool,
                                 on_select: Box<
            dyn Fn(&mut AgentPaneView, &mut Context<AgentPaneView>),
        >,
                                 cx: &mut Context<Self>| {
            div()
                .id(id)
                .mx(px(5.0))
                .px(px(9.0))
                .py(px(7.5))
                .rounded(px(8.0))
                .when(selected, |d| d.bg(row_selected))
                .hover(move |s| s.bg(if selected { row_selected } else { row_hover }))
                .flex()
                .items_start()
                .gap(px(10.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_select(this, cx);
                }))
                .child(
                    div()
                        .pt(px(2.0))
                        .flex_shrink_0()
                        .child(
                            Icon::new(icon)
                                .size(px(14.5))
                                .text_color(if selected {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                }),
                        ),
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .line_height(px(14.5))
                                .text_color(tokens.text_muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .w(px(16.0))
                        .pt(px(2.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(14.0))
                                    .text_color(tokens.text),
                            )
                        }),
                )
                .into_any_element()
        };

        let mut perm_rows = Vec::with_capacity(AgentPermissionMode::ALL.len());
        for &mode in AgentPermissionMode::ALL {
            perm_rows.push(render_option_row(
                SharedString::from(format!("sandbox-perm-{}", mode.wire_str())),
                permission_mode_icon(mode),
                mode.label(),
                mode.description(),
                cur_perm == mode,
                Box::new(move |this, cx| {
                    this.apply_sandbox_policy(mode, cur_sb, cur_net, cx);
                }),
                cx,
            ));
        }

        let mut sandbox_rows = Vec::with_capacity(AgentSandboxMode::ALL.len() + 1);
        for &mode in AgentSandboxMode::ALL {
            sandbox_rows.push(render_option_row(
                SharedString::from(format!("sandbox-fs-{}", mode.wire_str())),
                sandbox_mode_menu_icon(mode),
                mode.label(),
                mode.description(),
                cur_sb == mode,
                Box::new(move |this, cx| {
                    this.apply_sandbox_policy(cur_perm, mode, cur_net, cx);
                }),
                cx,
            ));
        }
        sandbox_rows.push(render_option_row(
            SharedString::from("sandbox-network-access"),
            IconName::Globe,
            "Network access",
            "Package registries, the agent's API and the hosts you allow",
            cur_net,
            Box::new(move |this, cx| {
                this.apply_sandbox_policy(cur_perm, cur_sb, !cur_net, cx);
            }),
            cx,
        ));

        let max_h = match (
            self.popover_anchors.pane.get(),
            self.popover_anchors.sandbox_trigger.get(),
        ) {
            (Some(pane), Some(trig)) => {
                let pane_y: f32 = pane.origin.y.into();
                let pane_h: f32 = pane.size.height.into();
                let trig_top = f32::from(trig.origin.y) - pane_y;
                let trig_bottom = trig_top + f32::from(trig.size.height);
                let space_below = (pane_h - trig_bottom - 18.0).max(0.0);
                let space_above = (trig_top - 18.0).max(0.0);
                space_above.max(space_below).clamp(200.0, 520.0)
            }
            _ => 420.0,
        };

        let card = div()
            .id("agent-sandbox-popover")
            .w(px(368.0))
            .max_w(px(400.0))
            .max_h(px(max_h))
            .overflow_y_scrollbar()
            .rounded(px(12.0))
            .bg(pop_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .py(px(6.0))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Section 1: Permissions
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(5.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Permissions"),
                    )
                    .when(self.pending_policy_restart, |el| {
                        el.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child("Applies after turn"),
                        )
                    }),
            )
            .child(div().flex().flex_col().gap(px(1.0)).children(perm_rows))
            // Divider
            .child(div().my(px(6.0)).h(px(1.0)).w_full().bg(tokens.border_subtle))
            // Section 2: Sandbox
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(2.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Sandbox"),
                    )
                    .when(!os_supported, |el| {
                        el.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child("Policy only"),
                        )
                    }),
            )
            .child(div().flex().flex_col().gap(px(1.0)).children(sandbox_rows));

        self.render_anchored_popover(
            &self.popover_anchors.sandbox_trigger,
            368.0,
            max_h,
            hero_mode,
            open_t,
            card,
            cx,
        )
    }

    // ── Floating Opaque LayerFS & Ephemeral Sandbox Workspace Popover ────────

    fn render_workspace_popover(
        &self,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
        let infra = &self.isolation_infra;

        let card = div()
            .id("agent-workspace-popover")
            .w(px(380.0))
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
            });

        self.render_anchored_popover(
            &self.popover_anchors.workspace_trigger,
            380.0,
            250.0,
            hero_mode,
            open_t,
            card,
            cx,
        )
    }

    // ── Floating Opaque MCP Drawer ───────────────────────────────────────────

    fn render_mcp_drawer(
        &self,
        hero_mode: bool,
        tokens: &ThemeTokens,
        open_t: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pop_bg = translucent_theme_surface(tokens, 0.03, 0.78);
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

        let card = div()
            .id("agent-mcp-drawer")
            .w(px(380.0))
            .max_h(px(440.0))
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
            );

        self.render_anchored_popover(
            &self.popover_anchors.mcp_trigger,
            380.0,
            360.0,
            hero_mode,
            open_t,
            card,
            cx,
        )
    }

    /// Positions a floating composer popover directly adjacent to its measured trigger button
    /// inside `agent-pane-root`, flipping above/below and clamping inside pane margins so it
    /// works consistently in both centered hero mode and bottom-docked chat mode.
    fn render_anchored_popover(
        &self,
        trigger_slot: &Rc<Cell<Option<Bounds<Pixels>>>>,
        card_w: f32,
        est_card_h: f32,
        hero_mode: bool,
        open_t: f32,
        card: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        if let (Some(pane), Some(trig)) = (self.popover_anchors.pane.get(), trigger_slot.get()) {
            let pane_x: f32 = pane.origin.x.into();
            let pane_y: f32 = pane.origin.y.into();
            let pane_w: f32 = pane.size.width.into();
            let pane_h: f32 = pane.size.height.into();
            let trig_left = f32::from(trig.origin.x) - pane_x;
            let trig_top = f32::from(trig.origin.y) - pane_y;
            let trig_bottom = trig_top + f32::from(trig.size.height);

            if pane_w > 40.0
                && pane_h > 40.0
                && trig_bottom >= -4.0
                && trig_top <= pane_h + 4.0
            {
                let edge_pad = 12.0;
                let gap = 6.0;
                let slide = (1.0 - open_t) * 6.0;
                let max_left = (pane_w - card_w - edge_pad).max(edge_pad);
                let left = trig_left.clamp(edge_pad, max_left);

                let space_below = (pane_h - trig_bottom - gap - edge_pad).max(0.0);
                let space_above = (trig_top - gap - edge_pad).max(0.0);
                let open_below = if hero_mode {
                    space_below >= est_card_h || space_below >= space_above
                } else {
                    space_above < est_card_h && space_below > space_above
                };

                let mut container = div().occlude().absolute().left(px(left)).opacity(open_t);
                if open_below {
                    let max_top = (pane_h - est_card_h - edge_pad).max(edge_pad);
                    let top = (trig_bottom + gap).min(max_top) - slide;
                    container = container.top(px(top));
                } else {
                    let max_bottom = (pane_h - est_card_h - edge_pad).max(edge_pad);
                    let bottom = (pane_h - trig_top + gap).min(max_bottom) - slide;
                    container = container.bottom(px(bottom));
                }
                return container.child(card).into_any_element();
            }
        }

        // Fallback before trigger bounds have been painted once
        let col_max_w = cx
            .global::<AppThemeState>()
            .settings
            .agent_transcript_width
            .max_width_px();
        div()
            .absolute()
            .bottom(px(96.0 - (1.0 - open_t) * 8.0))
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
        let sig = tc.input_json.len()
            ^ tc.file_path.as_ref().map_or(0, String::len).wrapping_mul(31)
            ^ tc.title.len().wrapping_mul(131);
        if let Some((cached_sig, cached_target)) =
            self.tool_preview_cache.borrow().get(&tc.call_id)
            && *cached_sig == sig
        {
            return cached_target.clone();
        }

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
        let mut found = None;
        for raw in candidates {
            let resolved = self.resolve_path(&raw);
            if resolved.is_file() {
                found = Some((resolved, false));
                break;
            }
            if resolved.is_dir() {
                found = Some((resolved, true));
                break;
            }
        }
        self.tool_preview_cache
            .borrow_mut()
            .insert(tc.call_id.clone(), (sig, found.clone()));
        found
    }
}

impl Render for AgentPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Pull any freshly-arrived ACP streaming deltas directly on the 120Hz frame boundary.
        let _ = self.sync_session_snapshot(cx);
        self.sync_elicitation_inputs(window, cx);

        let theme_state = cx.global::<AppThemeState>();
        let tokens = theme_state.tokens.clone();
        let backdrop_style = theme_state.settings.agent_backdrop_style;
        let is_hero = !self.has_conversation()
            && self.inspecting_worker_id.is_none()
            && self.inspecting_bg_job_id.is_none();
        let is_streaming = self.snapshot.status.is_busy();
        let has_running_workers =
            self.snapshot.active_subagent_count() > 0 || self.running_background_jobs_count() > 0;
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_anim_frame)
            .as_secs_f32()
            .min(0.05);
        self.last_anim_frame = now;

        let stream_catching_up = self.advance_smooth_stream(dt, cx.reduce_motion());

        // Energy-aware ~30Hz frame-clock: runs ONLY while content is actively streaming,
        // workers/scripts are executing, or LayerFS is busy. Drops to 0 FPS when idle so
        // long chats and background tabs consume zero CPU/GPU battery!
        let has_running_scripts = self.rich_ui.has_running_scripts();
        let needs_clock = self.is_tab_visible
            && (is_streaming
                || stream_catching_up
                || has_running_workers
                || has_running_scripts
                || self.layerfs_busy);
        if needs_clock && !cx.reduce_motion() {
            self.anim_phase = (self.anim_phase + dt * 1.4) % (std::f32::consts::TAU * 16.0);
        }
        self.ensure_anim_clock(needs_clock && (!cx.reduce_motion() || has_running_scripts), cx);

        let inspected_worker = self.inspecting_worker_id.as_deref().and_then(|wid| {
            self.snapshot
                .subagents
                .iter()
                .find(|w| w.id == wid)
                .cloned()
        });
        let inspected_bg_job = self.inspecting_bg_job_id.as_deref().and_then(|jid| {
            self.snapshot.items.iter().find_map(|it| match it {
                AgentTranscriptItem::Tool(tc) if tc.call_id == jid => Some(tc.clone()),
                _ => None,
            })
        });

        let pane_key = self.pane_id.0.as_u128() as u64;
        let stage_id = if is_hero {
            "hero".to_string()
        } else if let Some(w) = inspected_worker.as_ref() {
            format!("worker-{}", w.id)
        } else if let Some(j) = inspected_bg_job.as_ref() {
            format!("bgjob-{}", j.call_id)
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
        let agent_switch_pres = sample_presence(
            ("agent-ov-switcher", pane_key),
            self.overlay == ActiveOverlay::AgentSwitcher,
            popover_transition(),
            window,
            cx,
        );
        let sandbox_pres = sample_presence(
            ("agent-ov-sandbox", pane_key),
            self.overlay == ActiveOverlay::SandboxPopover,
            popover_transition(),
            window,
            cx,
        );
        let handoff_pres = sample_presence(
            ("agent-ov-handoff", pane_key),
            self.overlay == ActiveOverlay::HandoffPicker,
            popover_transition(),
            window,
            cx,
        );
        let history_pres = sample_presence(
            ("agent-ov-history", pane_key),
            self.overlay == ActiveOverlay::SessionHistory,
            popover_transition(),
            window,
            cx,
        );

        let worker_peek_overlay = if let Some(worker) = inspected_worker.as_ref() {
            let is_dark_pk = tokens.is_dark;
            let peek_bg = translucent_theme_surface(&tokens, 0.04, 0.95);
            let split_sid = self.snapshot.session_id.clone();
            let split_cwd = self.cwd.clone();
            let split_agent = self.agent_kind;
            Some(
                div()
                    .id("agent-worker-peek-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(Hsla::black().opacity(if is_dark_pk { 0.34 } else { 0.18 }))
                    .flex()
                    .items_start()
                    .justify_end()
                    .pt(px(content_top_clearance(&cx.global::<AppThemeState>().settings) + 10.0))
                    .pr(px(16.0))
                    .pb(px(120.0))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.inspecting_worker_id = None;
                        this.composer.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id("agent-worker-peek-sheet")
                            .occlude()
                            .w(px(620.0))
                            .max_w(relative(0.88))
                            .h_full()
                            .max_h(relative(0.88))
                            .rounded(px(14.0))
                            .bg(peek_bg)
                            .border_1()
                            .border_color(tokens.border_strong)
                            .shadow(popover_shadows(is_dark_pk))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(12.0))
                                    .py(px(7.0))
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
                                            .gap(px(6.0))
                                            .text_size(px(11.2))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_muted)
                                            .child(Icon::new(IconName::Cpu).size(px(12.0)).text_color(tokens.accent))
                                            .child("Worker Peek"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when_some(split_sid, |row, sid| {
                                                row.child(
                                                    Button::new("worker-peek-open-split")
                                                        .icon(IconName::Columns2)
                                                        .label("Open in Split")
                                                        .xsmall()
                                                        .ghost()
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.inspecting_worker_id = None;
                                                            cx.emit(AgentPaneEvent::OpenHistoryInSplit {
                                                                agent: split_agent,
                                                                cwd: split_cwd.clone(),
                                                                session_id: sid.clone(),
                                                            });
                                                            cx.notify();
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("worker-peek-close")
                                                    .icon(IconName::X)
                                                    .ghost()
                                                    .xsmall()
                                                    .tooltip("Close Peek (Esc)")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.inspecting_worker_id = None;
                                                        this.composer.read(cx).focus_handle(cx).focus(window, cx);
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(self.render_worker_inspector(worker, &tokens, stage_t, window, cx)),
                    )
                    .into_any_element(),
            )
        } else if let Some(job) = inspected_bg_job.as_ref() {
            let is_dark_pk = tokens.is_dark;
            let peek_bg = translucent_theme_surface(&tokens, 0.04, 0.95);
            Some(
                div()
                    .id("agent-bgjob-peek-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(Hsla::black().opacity(if is_dark_pk { 0.34 } else { 0.18 }))
                    .flex()
                    .items_start()
                    .justify_end()
                    .pt(px(content_top_clearance(&cx.global::<AppThemeState>().settings) + 10.0))
                    .pr(px(16.0))
                    .pb(px(120.0))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.inspecting_bg_job_id = None;
                        this.composer.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id("agent-bgjob-peek-sheet")
                            .occlude()
                            .w(px(620.0))
                            .max_w(relative(0.88))
                            .h_full()
                            .max_h(relative(0.88))
                            .rounded(px(14.0))
                            .bg(peek_bg)
                            .border_1()
                            .border_color(tokens.border_strong)
                            .shadow(popover_shadows(is_dark_pk))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(12.0))
                                    .py(px(7.0))
                                    .border_b_1()
                                    .border_color(tokens.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_size(px(11.2))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_muted)
                                            .child(Icon::new(IconName::SquareTerminal).size(px(12.0)).text_color(tokens.accent))
                                            .child("Background Job Peek"),
                                    )
                                    .child(
                                        Button::new("bgjob-peek-close")
                                            .icon(IconName::X)
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.inspecting_bg_job_id = None;
                                                this.composer.read(cx).focus_handle(cx).focus(window, cx);
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(self.render_bg_job_inspector(job, &tokens, stage_t, cx)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let stage_el = if is_hero {
            self.render_hero_stage(&tokens, window, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(self.render_transcript(&tokens, window, cx))
                .child({
                    let settings_ref = &cx.global::<AppThemeState>().settings;
                    let is_full_extended =
                        settings_ref.agent_composer_shape == AgentComposerShape::FullExtended;
                    let max_w = settings_ref.agent_transcript_width.max_width_px();
                    if is_full_extended {
                        div()
                            .flex_shrink_0()
                            .w_full()
                            .pt(px(4.0))
                            .child(self.render_composer_dock(&tokens, false, window, cx))
                    } else {
                        div()
                            .flex_shrink_0()
                            .px(px(22.0))
                            .pb(px(14.0))
                            .pt(px(4.0))
                            .child(
                                div()
                                    .w_full()
                                    .when_some(max_w, |d, mw| d.max_w(px(mw)))
                                    .mx_auto()
                                    .child(self.render_composer_dock(&tokens, false, window, cx)),
                            )
                    }
                })
                .into_any_element()
        };

        let model_overlay = model_pres.should_render().then(|| {
            let model_opt = self.snapshot.config_option("model");
            let thinking_opt = self
                .snapshot
                .config_option("thought_level")
                .or_else(|| self.snapshot.config_option("thinking"));
            let (fallback_id, _) = self.agent_kind.default_model_placeholder();
            let model_raw_id = model_opt
                .map(|o| o.current_value.clone())
                .unwrap_or_else(|| fallback_id.to_string());
            self.render_model_and_provider_popover(
                model_opt,
                thinking_opt,
                &model_raw_id,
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
            self.render_mcp_drawer(is_hero, &tokens, mcp_pres.progress.clamp(0.0, 1.0), window, cx)
        });
        let ws_overlay = ws_pres.should_render().then(|| {
            self.render_workspace_popover(is_hero, &tokens, ws_pres.progress.clamp(0.0, 1.0), cx)
        });
        let agent_switch_overlay = agent_switch_pres.should_render().then(|| {
            self.render_agent_switcher_popover(
                is_hero,
                &tokens,
                agent_switch_pres.progress.clamp(0.0, 1.0),
                cx,
            )
        });
        let sandbox_overlay = sandbox_pres.should_render().then(|| {
            self.render_sandbox_popover(is_hero, &tokens, sandbox_pres.progress.clamp(0.0, 1.0), cx)
        });
        let handoff_overlay = handoff_pres.should_render().then(|| {
            self.render_handoff_picker_overlay(&tokens, handoff_pres.progress.clamp(0.0, 1.0), cx)
        });
        let history_overlay = history_pres.should_render().then(|| {
            self.render_history_drawer(&tokens, history_pres.progress.clamp(0.0, 1.0), cx)
        });

        let lightbox_overlay = self.lightbox_image.clone().map(|(name, preview)| {
            let is_dark = tokens.is_dark;
            div()
                .id("agent-image-lightbox")
                .occlude()
                .absolute()
                .inset_0()
                .bg(Hsla::black().opacity(if is_dark { 0.72 } else { 0.52 }))
                .flex()
                .items_center()
                .justify_center()
                .p(px(28.0))
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.lightbox_image = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("agent-image-lightbox-card")
                        .max_w(relative(0.90))
                        .max_h(relative(0.88))
                        .rounded(px(14.0))
                        .bg(if is_dark {
                            rgb_hex(0x161719)
                        } else {
                            Hsla::white()
                        })
                        .border_1()
                        .border_color(tokens.border_strong)
                        .shadow(popover_shadows(is_dark))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(px(12.0))
                                .py(px(8.0))
                                .border_b_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(name),
                                )
                                .child(
                                    Button::new("agent-image-lightbox-close")
                                        .icon(IconName::X)
                                        .ghost()
                                        .xsmall()
                                        .accessibility_label("Close image preview")
                                        .tooltip("Close (Esc)")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.lightbox_image = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .p(px(12.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    img(preview)
                                        .max_w(px(760.0))
                                        .max_h(px(540.0))
                                        .rounded(px(8.0))
                                        .object_fit(ObjectFit::Contain),
                                ),
                        ),
                )
        });

        div()
            .id(("agent-pane-root", self.pane_id.0.as_u128() as usize))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &ToggleFind, window, cx| {
                this.open_transcript_search(window, cx);
            }))
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach_paths(paths.paths().to_vec(), window, cx);
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.emit(AgentPaneEvent::Focused(this.pane_id));
                    crate::browser_pane::ensure_gpui_first_responder(window, true);
                    if this.overlay != ActiveOverlay::None {
                        this.overlay = ActiveOverlay::None;
                        this.composer.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    } else if !this.composer.read(cx).focus_handle(cx).is_focused(window)
                        && !this.has_secondary_input_focused(window, cx)
                    {
                        this.focus_handle.focus(window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.emit(AgentPaneEvent::ContextMenu {
                        pane_id: this.pane_id,
                        position: ev.position,
                    });
                    cx.stop_propagation();
                }),
            )
            // Measure pane bounds for trigger-anchored composer popovers
            .child(bounds_probe(Rc::clone(&self.popover_anchors.pane)))
            // Grainy atmospheric gradient backdrop over macOS Liquid Glass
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
                        cx.reduce_motion(),
                    )),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .opacity(stage_t)
                    .pt(px((1.0 - stage_t) * 4.0))
                    .child(stage_el),
            )
            .when_some(model_overlay, |el, ov| el.child(ov))
            .when_some(ctx_overlay, |el, ov| el.child(ov))
            .when_some(todo_overlay, |el, ov| el.child(ov))
            .when_some(mcp_overlay, |el, ov| el.child(ov))
            .when_some(ws_overlay, |el, ov| el.child(ov))
            .when_some(agent_switch_overlay, |el, ov| el.child(ov))
            .when_some(sandbox_overlay, |el, ov| el.child(ov))
            .when_some(handoff_overlay, |el, ov| el.child(ov))
            .when_some(history_overlay, |el, ov| el.child(ov))
            .when_some(worker_peek_overlay, |el, ov| el.child(ov))
            .when_some(lightbox_overlay, |el, ov| el.child(ov))
    }
}

#[derive(Clone, Default)]
struct PopoverAnchorBounds {
    pane: Rc<Cell<Option<Bounds<Pixels>>>>,
    model_trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    agent_trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    sandbox_trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    workspace_trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    mcp_trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
}

fn bounds_probe(slot: Rc<Cell<Option<Bounds<Pixels>>>>) -> AnyElement {
    canvas(
        move |bounds, _window, _cx| {
            if f32::from(bounds.size.width) > 0.5 && f32::from(bounds.size.height) > 0.5 {
                slot.set(Some(bounds));
            }
        },
        |_bounds, _, _window, _cx| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn content_top_clearance(settings: &term_core::AppSettings) -> f32 {
    match settings.layout {
        term_core::LayoutMode::Float => 52.0,
        term_core::LayoutMode::Rail if settings.rail_side == term_core::RailSide::Right => 34.0,
        _ => 14.0,
    }
}

fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

// ── Helpers & Pure Rendering Components ──────────────────────────────────────

fn collect_effective_mcp_servers(
    agent_kind: AgentKind,
    cwd: &PathBuf,
    cx: &App,
) -> (Option<String>, Vec<McpServerEntry>) {
    let s = &cx.global::<AppThemeState>().settings;
    let mut servers = discover_mcp_servers_with_enabled(
        Some(cwd.as_path()),
        &s.agent_custom_mcp_servers,
        &s.agent_disabled_mcp_servers,
        &s.agent_enabled_mcp_servers,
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
    let mut existing = existing;
    for mut entry in iso_servers {
        let key = entry.name.to_ascii_lowercase();
        if existing.insert(key.clone()) {
            if disabled.contains(&key) {
                entry.enabled = false;
            }
            servers.push(entry);
        }
    }
    for mut entry in [
        build_builtin_browser_mcp_server(),
        build_builtin_memory_mcp_server(cwd.as_path()),
        build_builtin_workspace_mcp_server(),
    ]
    .into_iter()
    .flatten()
    {
        let key = entry.name.to_ascii_lowercase();
        if existing.insert(key.clone()) {
            if disabled.contains(&key) {
                entry.enabled = false;
            }
            servers.push(entry);
        }
    }
    (
        s.agent_binary_override(agent_kind).map(str::to_string),
        servers,
    )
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

fn compute_user_turns_index(items: &[AgentTranscriptItem]) -> (Vec<(usize, String)>, Vec<f32>) {
    let mut user_turns: Vec<(usize, String)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if let AgentTranscriptItem::User { text, images, .. } = item {
            let clean = sanitize_user_message_for_display(text);
            let snippet = if !clean.trim().is_empty() {
                clean
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(56)
                    .collect()
            } else if images.len() == 1 {
                format!("[Image: {}]", images[0].name)
            } else if !images.is_empty() {
                format!("[{} images]", images.len())
            } else {
                String::new()
            };
            user_turns.push((i, snippet));
        }
    }
    let total_turns = user_turns.len();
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
    (user_turns, user_positions)
}

/// Computes `(common_prefix, common_suffix)` between two row slices so incremental
/// transcript updates splice only the minimal changed window and never reset scroll state.
fn compute_minimal_row_diff<T: PartialEq>(old: &[T], new: &[T]) -> (usize, usize) {
    let mut prefix = 0usize;
    let min_len = old.len().min(new.len());
    while prefix < min_len && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    let rem_old = old.len() - prefix;
    let rem_new = new.len() - prefix;
    let max_suffix = rem_old.min(rem_new);
    while suffix < max_suffix && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix] {
        suffix += 1;
    }
    (prefix, suffix)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TranscriptRowDiffPlan {
    prefix: usize,
    suffix: usize,
    splice: Option<(std::ops::Range<usize>, usize)>,
    remeasure_ranges: Vec<std::ops::Range<usize>>,
}

fn same_surviving_group_row(a: &TranscriptRowSpec, b: &TranscriptRowSpec) -> bool {
    match (a, b) {
        (
            TranscriptRowSpec::FoldedWorkGroup { start_idx: sa, .. },
            TranscriptRowSpec::FoldedWorkGroup { start_idx: sb, .. },
        ) => sa == sb,
        (
            TranscriptRowSpec::GroupedReads { start_idx: sa, .. },
            TranscriptRowSpec::GroupedReads { start_idx: sb, .. },
        ) => sa == sb,
        _ => false,
    }
}

/// Plans minimal `ListState` mutations (`splice` + `remeasure_items`) for a transcript row
/// update without needlessly wiping `offset_in_item` on in-place group growth or fold-in.
fn plan_transcript_row_diff(
    old: &[TranscriptRowSpec],
    new: &[TranscriptRowSpec],
) -> TranscriptRowDiffPlan {
    let (prefix, suffix) = compute_minimal_row_diff(old, new);
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;

    if prefix == old_end && prefix == new_end {
        return TranscriptRowDiffPlan {
            prefix,
            suffix,
            splice: None,
            remeasure_ranges: Vec::new(),
        };
    }

    // Same row count in the changed window: update in-place via `remeasure_items` only so GPUI
    // preserves `anchor.position.offset_in_item` for every surviving row.
    if old_end - prefix == new_end - prefix {
        return TranscriptRowDiffPlan {
            prefix,
            suffix,
            splice: None,
            remeasure_ranges: vec![prefix..new_end],
        };
    }

    // Row count changed, but any leading `FoldedWorkGroup` / `GroupedReads` with the same
    // `start_idx` survives in-place (e.g. a trailing live tool folding into the work group).
    let mut splice_start = prefix;
    while splice_start < old_end
        && splice_start < new_end
        && same_surviving_group_row(&old[splice_start], &new[splice_start])
    {
        splice_start += 1;
    }

    let splice = Some((splice_start..old_end, new_end - splice_start));
    let remeasure_ranges = if new_end > prefix {
        vec![prefix..new_end]
    } else {
        Vec::new()
    };

    TranscriptRowDiffPlan {
        prefix,
        suffix,
        splice,
        remeasure_ranges,
    }
}

/// Builds the virtualized `MessageScroller` row specification from `snapshot.items`,
/// folding consecutive completed tool calls into semantic work groups while keeping
/// the active/streaming tail unfolded.
fn build_transcript_row_specs(
    items: &[AgentTranscriptItem],
    fold_work: bool,
    group_reads: bool,
    is_session_busy: bool,
) -> (Vec<TranscriptRowSpec>, HashMap<usize, usize>) {
    let mut rows: Vec<TranscriptRowSpec> = Vec::with_capacity(items.len() + 1);
    let mut user_turn_rows: HashMap<usize, usize> = HashMap::new();
    let mut cur_user_turn_idx = 0usize;
    let mut idx = 0usize;

    while idx < items.len() {
        if fold_work && is_foldable_work_item(&items[idx]) {
            let start = idx;
            while idx < items.len() && is_foldable_work_item(&items[idx]) {
                idx += 1;
            }
            // Keep any trailing running tool(s) visible outside the folded prefix!
            let mut split_end = idx;
            while split_end > start
                && matches!(
                    &items[split_end - 1],
                    AgentTranscriptItem::Tool(t) if t.status == AgentToolStatus::Running
                )
            {
                split_end -= 1;
            }
            if split_end.saturating_sub(start) >= 2 {
                let has_following = items[split_end..].iter().any(|it| {
                    matches!(
                        it,
                        AgentTranscriptItem::Assistant { .. } | AgentTranscriptItem::User { .. }
                    )
                }) || !is_session_busy;
                let has_running_in_prefix = items[start..split_end].iter().any(|it| {
                    matches!(it, AgentTranscriptItem::Tool(t) if t.status == AgentToolStatus::Running)
                });
                rows.push(TranscriptRowSpec::FoldedWorkGroup {
                    start_idx: start,
                    end_idx: split_end,
                    is_finished: !has_running_in_prefix && has_following,
                    turn_idx: cur_user_turn_idx,
                });
                for live_i in split_end..idx {
                    rows.push(TranscriptRowSpec::Item {
                        item_idx: live_i,
                        turn_idx: cur_user_turn_idx,
                    });
                }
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
            if idx - start >= 2 {
                rows.push(TranscriptRowSpec::GroupedReads {
                    start_idx: start,
                    end_idx: idx,
                    turn_idx: cur_user_turn_idx,
                });
            } else {
                rows.push(TranscriptRowSpec::Item {
                    item_idx: start,
                    turn_idx: cur_user_turn_idx,
                });
            }
            continue;
        }

        match &items[idx] {
            AgentTranscriptItem::User { .. } => {
                let r_idx = rows.len();
                rows.push(TranscriptRowSpec::Item {
                    item_idx: idx,
                    turn_idx: cur_user_turn_idx,
                });
                user_turn_rows.insert(cur_user_turn_idx, r_idx);
                cur_user_turn_idx += 1;
            }
            AgentTranscriptItem::Tool(tc) => {
                if !is_irc_write_tool(tc) {
                    rows.push(TranscriptRowSpec::Item {
                        item_idx: idx,
                        turn_idx: cur_user_turn_idx,
                    });
                }
            }
            AgentTranscriptItem::Permission(p) if p.resolved.is_none() => {}
            AgentTranscriptItem::Elicitation(e) if e.resolved.is_none() => {}
            _ => {
                rows.push(TranscriptRowSpec::Item {
                    item_idx: idx,
                    turn_idx: cur_user_turn_idx,
                });
            }
        }
        idx += 1;
    }

    rows.push(TranscriptRowSpec::BottomPad);
    (rows, user_turn_rows)
}

fn summarize_work_group(run: &[AgentTranscriptItem]) -> String {
    let mut reads = 0usize;
    let mut searches = 0usize;
    let mut edits = 0usize;
    let mut cmds = 0usize;
    let mut web = 0usize;
    let mut subagents = 0usize;
    let mut other = 0usize;
    let mut thoughts = 0usize;

    for it in run {
        match it {
            AgentTranscriptItem::Thinking { .. } => thoughts += 1,
            AgentTranscriptItem::Tool(tc) => match tc.category {
                AgentToolCategory::Read => reads += 1,
                AgentToolCategory::Search => searches += 1,
                AgentToolCategory::Edit => edits += 1,
                AgentToolCategory::Shell => cmds += 1,
                AgentToolCategory::Web => web += 1,
                AgentToolCategory::Subagent => subagents += 1,
                _ => other += 1,
            },
            _ => {}
        }
    }

    let mut parts: Vec<String> = Vec::new();
    if reads > 0 {
        parts.push(format!(
            "read {} file{}",
            reads,
            if reads == 1 { "" } else { "s" }
        ));
    }
    if searches > 0 {
        parts.push(format!(
            "searched {}",
            if searches == 1 {
                "once".to_string()
            } else {
                format!("{searches}×")
            }
        ));
    }
    if edits > 0 {
        parts.push(format!(
            "edited {} file{}",
            edits,
            if edits == 1 { "" } else { "s" }
        ));
    }
    if cmds > 0 {
        parts.push(format!(
            "ran {} command{}",
            cmds,
            if cmds == 1 { "" } else { "s" }
        ));
    }
    if web > 0 {
        parts.push(format!(
            "checked {} web source{}",
            web,
            if web == 1 { "" } else { "s" }
        ));
    }
    if subagents > 0 {
        parts.push(format!(
            "ran {} worker{}",
            subagents,
            if subagents == 1 { "" } else { "s" }
        ));
    }
    if other > 0 {
        parts.push(format!(
            "ran {} tool{}",
            other,
            if other == 1 { "" } else { "s" }
        ));
    }
    if parts.is_empty() {
        return if thoughts > 0 {
            format!("Reasoned ({thoughts} step{})", if thoughts == 1 { "" } else { "s" })
        } else {
            format!("Worked · {} steps", run.len())
        };
    }
    let mut joined = parts.join(", ");
    if let Some(first) = joined.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    joined
}

fn extract_active_mention_query(text: &str) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        let b = bytes[i - 1];
        if b.is_ascii_whitespace() {
            return None;
        }
        if b == b'@' {
            let at_idx = i - 1;
            if at_idx == 0 || bytes[at_idx - 1].is_ascii_whitespace() {
                let query = text[at_idx + 1..].to_string();
                return Some((at_idx, query));
            }
            return None;
        }
        i -= 1;
    }
    None
}

fn collect_workspace_file_candidates(root: &std::path::Path, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if name_s.starts_with('.')
                || matches!(
                    name_s.as_ref(),
                    "target" | "node_modules" | "dist" | "build" | ".git" | "__pycache__"
                )
            {
                continue;
            }
            if p.is_dir() {
                if stack.len() < 256 {
                    stack.push(p);
                }
            } else if p.is_file()
                && let Ok(rel) = p.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out.sort();
    out
}

fn resolve_composer_mention_context(
    mention: &ComposerMention,
    cwd: &std::path::Path,
) -> Option<String> {
    match mention {
        ComposerMention::File { rel_path } => {
            let full = cwd.join(rel_path);
            let raw = std::fs::read_to_string(&full).ok()?;
            let trimmed: String = raw.chars().take(12_000).collect();
            Some(format!(
                "<attached-context kind=\"file\" path=\"{rel_path}\">\n{trimmed}\n</attached-context>"
            ))
        }
        ComposerMention::GitDiff { staged } => {
            let root = git_repo_root(cwd)?;
            let scope = if *staged {
                GitDiffScope::Staged
            } else {
                GitDiffScope::WorkingTree
            };
            let patch = git_unified_patch(&root, &scope).ok()?;
            let trimmed: String = patch.chars().take(12_000).collect();
            let kind = if *staged { "staged-diff" } else { "git-diff" };
            Some(format!(
                "<attached-context kind=\"{kind}\">\n{trimmed}\n</attached-context>"
            ))
        }
        ComposerMention::GitBranch => {
            let root = git_repo_root(cwd)?;
            let ctx = detect_git_context(&root);
            let branch = ctx
                .as_ref()
                .and_then(|g| g.branch.clone())
                .unwrap_or_else(|| "HEAD".to_string());
            let commits = git_list_commits(&root, 8, None)
                .unwrap_or_default()
                .into_iter()
                .map(|c| format!("- {} {}", c.short_sha, c.subject))
                .collect::<Vec<_>>()
                .join("\n");
            Some(format!(
                "<attached-context kind=\"git-branch\" branch=\"{branch}\">\n{commits}\n</attached-context>"
            ))
        }
        ComposerMention::WorkspaceStatus => {
            let dirty = collect_git_modified_paths(cwd);
            let list = dirty
                .iter()
                .take(25)
                .filter_map(|p| p.strip_prefix(cwd).ok())
                .map(|p| format!("- {}", p.display()))
                .collect::<Vec<_>>()
                .join("\n");
            Some(format!(
                "<attached-context kind=\"workspace\" cwd=\"{}\">\nModified files ({}):\n{list}\n</attached-context>",
                cwd.display(),
                dirty.len()
            ))
        }
    }
}

fn transcript_item_contains(item: &AgentTranscriptItem, needle_lower: &str) -> bool {
    match item {
        AgentTranscriptItem::User { text, .. } => sanitize_user_message_for_display(text)
            .to_ascii_lowercase()
            .contains(needle_lower),
        AgentTranscriptItem::Thinking { text, .. }
        | AgentTranscriptItem::Assistant { text, .. }
        | AgentTranscriptItem::Notice { text, .. } => {
            text.to_ascii_lowercase().contains(needle_lower)
        }
        AgentTranscriptItem::Tool(tc) => {
            tc.title.to_ascii_lowercase().contains(needle_lower)
                || tc.output_text.to_ascii_lowercase().contains(needle_lower)
                || tc
                    .file_path
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(needle_lower))
        }
        AgentTranscriptItem::Permission(p) => {
            p.summary.to_ascii_lowercase().contains(needle_lower)
        }
        AgentTranscriptItem::Elicitation(e) => {
            e.message.to_ascii_lowercase().contains(needle_lower)
        }
        AgentTranscriptItem::Irc { body, from, to, .. } => {
            body.to_ascii_lowercase().contains(needle_lower)
                || from.to_ascii_lowercase().contains(needle_lower)
                || to.to_ascii_lowercase().contains(needle_lower)
        }
        AgentTranscriptItem::Compaction { .. } => false,
    }
}

fn build_handoff_brief(snap: &AgentTranscriptState, cwd: &std::path::Path) -> String {
    let first_user = snap
        .items
        .iter()
        .find_map(|it| match it {
            AgentTranscriptItem::User { text, .. } if !text.trim().is_empty() => Some(
                sanitize_user_message_for_display(text)
                    .trim()
                    .chars()
                    .take(1_200)
                    .collect::<String>(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    let mut recent: Vec<String> = Vec::new();
    for it in snap.items.iter().rev() {
        match it {
            AgentTranscriptItem::User { text, .. } if !text.trim().is_empty() => {
                recent.push(format!(
                    "User: {}",
                    sanitize_user_message_for_display(text)
                        .trim()
                        .chars()
                        .take(500)
                        .collect::<String>()
                ));
            }
            AgentTranscriptItem::Assistant { text, .. } if !text.trim().is_empty() => {
                recent.push(format!(
                    "Assistant: {}",
                    text.trim().chars().take(800).collect::<String>()
                ));
            }
            _ => {}
        }
        if recent.len() >= 6 {
            break;
        }
    }
    recent.reverse();

    let mut touched: Vec<String> = snap
        .checkpoints
        .reviews
        .keys()
        .map(|p| p.display().to_string())
        .collect();
    if touched.is_empty() {
        for it in &snap.items {
            if let AgentTranscriptItem::Tool(tc) = it
                && tc.category == AgentToolCategory::Edit
                && let Some(fp) = &tc.file_path
                && !touched.contains(fp)
            {
                touched.push(fp.clone());
            }
        }
    }
    touched.truncate(12);

    let mut out = format!(
        "Continuing work in `{}` handed off from {}.\n\n",
        cwd.display(),
        snap.agent_kind.display_name()
    );
    if !first_user.is_empty() {
        out.push_str("## Original Goal\n");
        out.push_str(&first_user);
        out.push_str("\n\n");
    }
    if !touched.is_empty() {
        out.push_str("## Touched Files\n");
        for f in &touched {
            out.push_str(&format!("- `{f}`\n"));
        }
        out.push('\n');
    }
    if !recent.is_empty() {
        out.push_str("## Recent Progress\n");
        for r in &recent {
            out.push_str(r);
            out.push_str("\n\n");
        }
    }
    out.push_str("Please pick up from here and continue.");
    out
}

fn sample_prompt_rail_indices(total: usize, active: usize, cap: usize) -> Vec<usize> {
    if total == 0 {
        return Vec::new();
    }
    if total <= cap || cap < 3 {
        return (0..total).collect();
    }
    let mut out: Vec<usize> = Vec::with_capacity(cap + 1);
    for k in 0..cap {
        let idx = k * (total - 1) / (cap - 1);
        if out.last().copied() != Some(idx) {
            out.push(idx);
        }
    }
    let clamped_active = active.min(total - 1);
    if !out.contains(&clamped_active) {
        out.push(clamped_active);
        out.sort_unstable();
    }
    out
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
            AgentTranscriptItem::Elicitation(e) => {
                bytes += e.message.len();
                if let Some(meta) = &e.plan_review {
                    bytes = bytes
                        .wrapping_add(meta.content.len())
                        .wrapping_add(meta.plan_path.as_deref().map_or(0, str::len));
                }
            }
            AgentTranscriptItem::Compaction {
                tokens_before,
                tokens_after,
                error,
                ..
            } => {
                bytes = bytes
                    .wrapping_add(tokens_before.unwrap_or(0) as usize)
                    .wrapping_add(tokens_after.unwrap_or(0) as usize)
                    .wrapping_add(error.as_deref().map_or(0, str::len));
            }
            AgentTranscriptItem::Notice { text, .. } => bytes += text.len(),
            AgentTranscriptItem::Irc {
                from,
                to,
                body,
                status,
                ..
            } => {
                bytes += from.len()
                    + to.len()
                    + body.len()
                    + status.as_deref().map_or(0, str::len);
            }
        }
    }
    (snap.items.len(), bytes)
}

fn format_compaction_divider_label(
    tokens_before: Option<u64>,
    tokens_after: Option<u64>,
    error: Option<&str>,
) -> String {
    if let Some(err) = error {
        let trimmed = err.trim();
        if trimmed.is_empty() {
            return "compaction failed".to_string();
        }
        return format!("compaction failed ({trimmed})");
    }
    match (tokens_before, tokens_after) {
        (Some(before), Some(after)) => {
            format!(
                "compacted ({} tokens → {} tokens)",
                format_tokens(before),
                format_tokens(after)
            )
        }
        (Some(before), None) => format!("compacted ({} tokens)", format_tokens(before)),
        (None, Some(after)) => format!("compacted (→ {} tokens)", format_tokens(after)),
        (None, None) => "compacted".to_string(),
    }
}

fn is_background_job_tool(tc: &AgentToolCall) -> bool {
    tc.status == AgentToolStatus::Running
        && tc.category != AgentToolCategory::Subagent
        && (tc.category == AgentToolCategory::Shell
            || matches!(tc.name.as_str(), "eval" | "wait"))
}

fn is_irc_write_tool(tc: &AgentToolCall) -> bool {
    tc.name.eq_ignore_ascii_case("write")
        && tc
            .file_path
            .as_deref()
            .is_some_and(|p| p.starts_with("agent://"))
}

fn resolve_irc_worker_id(label: &str) -> &str {
    let trimmed = label.trim();
    let without_role = trimmed
        .split_once(" (")
        .map(|(head, _)| head)
        .unwrap_or(trimmed);
    let without_subpath = without_role
        .split_once('/')
        .map(|(head, _)| head)
        .unwrap_or(without_role);
    without_subpath.trim()
}

fn is_foldable_work_item(item: &AgentTranscriptItem) -> bool {
    match item {
        AgentTranscriptItem::Thinking { .. } => true,
        AgentTranscriptItem::Tool(tc) => !is_irc_write_tool(tc),
        _ => false,
    }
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

fn humanize_provider_name(prefix: &str) -> String {
    prefix
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| match part {
            "ai" => "AI".to_string(),
            "aws" => "AWS".to_string(),
            "cli" => "CLI".to_string(),
            "gcp" => "GCP".to_string(),
            "xai" => "xAI".to_string(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn custom_provider_color(prefix: &str) -> Hsla {
    const PALETTE: &[u32] = &[
        0x2DD4BF, 0xA78BFA, 0xF59E0B, 0xFB7185, 0x60A5FA, 0x4ADE80, 0xE879F9, 0x38BDF8,
    ];
    let hash = prefix
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    rgb_hex(PALETTE[(hash as usize) % PALETTE.len()])
}

pub fn infer_provider_meta(model_id: &str) -> (String, String, &'static str, Hsla) {
    let lower = model_id.trim().to_ascii_lowercase();
    if let Some((raw_prefix, _)) = lower.split_once('/') {
        let prefix = raw_prefix.trim();
        if !prefix.is_empty() {
            return match prefix {
                "google-vertex" | "vertex" | "vertex-ai" => (
                    prefix.to_string(),
                    if prefix == "vertex" {
                        "Vertex".to_string()
                    } else {
                        "Vertex AI".to_string()
                    },
                    "V",
                    rgb_hex(0x4285F4),
                ),
                "google-ai-ultra" => (
                    prefix.to_string(),
                    "Google AI Ultra".to_string(),
                    "G",
                    rgb_hex(0x38BDF8),
                ),
                "google-antigravity" => (
                    prefix.to_string(),
                    "Antigravity".to_string(),
                    "G",
                    rgb_hex(0x38BDF8),
                ),
                "google-gemini-cli" => (
                    prefix.to_string(),
                    "Gemini CLI".to_string(),
                    "G",
                    rgb_hex(0x38BDF8),
                ),
                "google" | "gemini" => {
                    (prefix.to_string(), "Google".to_string(), "G", rgb_hex(0x38BDF8))
                }
                "anthropic" => (
                    prefix.to_string(),
                    "Anthropic".to_string(),
                    "A",
                    rgb_hex(0xE89B6C),
                ),
                "openai-codex" => (
                    prefix.to_string(),
                    "OpenAI Codex".to_string(),
                    "C",
                    rgb_hex(0x10B981),
                ),
                "openai" => (
                    prefix.to_string(),
                    "OpenAI".to_string(),
                    "O",
                    rgb_hex(0x34D399),
                ),
                "deepseek" => (
                    prefix.to_string(),
                    "DeepSeek".to_string(),
                    "D",
                    rgb_hex(0x818CF8),
                ),
                "xai" => (prefix.to_string(), "xAI".to_string(), "X", rgb_hex(0xCBD5E1)),
                "fireworks" => (
                    prefix.to_string(),
                    "Fireworks".to_string(),
                    "F",
                    rgb_hex(0xFB923C),
                ),
                "openrouter" => (
                    prefix.to_string(),
                    "OpenRouter".to_string(),
                    "R",
                    rgb_hex(0xF472B6),
                ),
                "amazon-bedrock" | "bedrock" => (
                    prefix.to_string(),
                    "Bedrock".to_string(),
                    "B",
                    rgb_hex(0xF59E0B),
                ),
                "github-copilot" | "copilot" => (
                    prefix.to_string(),
                    "Copilot".to_string(),
                    "C",
                    rgb_hex(0x60A5FA),
                ),
                "ollama" | "lmstudio" | "local" | "mlx" => (
                    prefix.to_string(),
                    humanize_provider_name(prefix),
                    "L",
                    rgb_hex(0xA78BFA),
                ),
                "mistral" => (
                    prefix.to_string(),
                    "Mistral".to_string(),
                    "M",
                    rgb_hex(0xFB7185),
                ),
                "meta" => (
                    prefix.to_string(),
                    "Meta".to_string(),
                    "M",
                    rgb_hex(0x60A5FA),
                ),
                "kimi" | "moonshot" => (
                    prefix.to_string(),
                    "Kimi".to_string(),
                    "K",
                    rgb_hex(0x22D3EE),
                ),
                other => (
                    other.to_string(),
                    humanize_provider_name(other),
                    "P",
                    custom_provider_color(other),
                ),
            };
        }
    }

    if lower.contains("gemini") || lower.contains("google") {
        ("google".to_string(), "Google".to_string(), "G", rgb_hex(0x38BDF8))
    } else if lower.contains("claude") || lower.contains("anthropic") {
        (
            "anthropic".to_string(),
            "Anthropic".to_string(),
            "A",
            rgb_hex(0xE89B6C),
        )
    } else if lower.contains("codex") {
        (
            "openai-codex".to_string(),
            "OpenAI Codex".to_string(),
            "C",
            rgb_hex(0x10B981),
        )
    } else if lower.contains("openai") || lower.contains("gpt-") {
        ("openai".to_string(), "OpenAI".to_string(), "O", rgb_hex(0x34D399))
    } else if lower.contains("deepseek") {
        (
            "deepseek".to_string(),
            "DeepSeek".to_string(),
            "D",
            rgb_hex(0x818CF8),
        )
    } else if lower.contains("xai") || lower.contains("grok") {
        ("xai".to_string(), "xAI".to_string(), "X", rgb_hex(0xCBD5E1))
    } else if lower.contains("llama") || lower.contains("muse") {
        ("meta".to_string(), "Meta".to_string(), "M", rgb_hex(0x60A5FA))
    } else {
        ("omp".to_string(), "OMP".to_string(), "M", rgb_hex(0x8AC5BD))
    }
}

/// Derives a translucent glass surface directly from the active theme's `pane_bg` / `pill_bg`
/// and `accent` so composers, task chips, inspector cards, and popovers share the user's exact
/// LiquidGlass / Clear / Solid translucency and theme hue.
fn translucent_theme_surface(tokens: &ThemeTokens, tint_accent: f32, glass_alpha_floor: f32) -> Hsla {
    let base = mix_hsla(tokens.pane_bg, tokens.pill_bg, 0.35);
    let tinted = if tint_accent > 0.0 {
        mix_hsla(base, tokens.accent, tint_accent)
    } else {
        base
    };
    let alpha = if tokens.pane_bg.a >= 0.99 {
        1.0
    } else {
        tokens.pane_bg.a.max(glass_alpha_floor).min(0.90)
    };
    tinted.opacity(alpha)
}

fn short_effort_label(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => "Off".to_string(),
        "minimal" | "min" => "Min".to_string(),
        "low" => "Low".to_string(),
        "medium" | "med" => "Med".to_string(),
        "high" => "High".to_string(),
        "xhigh" => "XHigh".to_string(),
        "max" => "Max".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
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

fn permission_mode_icon(mode: AgentPermissionMode) -> IconName {
    match mode {
        AgentPermissionMode::Supervised => IconName::Lock,
        AgentPermissionMode::AutoAcceptEdits => IconName::FilePen,
        AgentPermissionMode::Auto => IconName::ShieldCheck,
        AgentPermissionMode::FullAccess => IconName::LockOpen,
    }
}

fn sandbox_mode_menu_icon(mode: AgentSandboxMode) -> IconName {
    match mode {
        AgentSandboxMode::Off => IconName::Ban,
        AgentSandboxMode::WorkspaceWrite => IconName::FolderPen,
        AgentSandboxMode::ReadOnly => IconName::Eye,
    }
}

fn sandbox_mode_badge_icon(mode: AgentSandboxMode) -> Option<IconName> {
    match mode {
        AgentSandboxMode::Off => None,
        AgentSandboxMode::WorkspaceWrite => Some(IconName::FolderPen),
        AgentSandboxMode::ReadOnly => Some(IconName::Eye),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectBashCommand {
    command: String,
    display_text: String,
    include_in_context: bool,
}

fn parse_direct_bash_command(input: &str) -> Option<DirectBashCommand> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("!!") {
        let cmd = rest.trim();
        if cmd.is_empty() {
            return None;
        }
        return Some(DirectBashCommand {
            command: cmd.to_string(),
            display_text: format!("!!{cmd}"),
            include_in_context: false,
        });
    }
    if let Some(rest) = trimmed.strip_prefix('!') {
        let cmd = rest.trim();
        if cmd.is_empty() {
            return None;
        }
        return Some(DirectBashCommand {
            command: cmd.to_string(),
            display_text: format!("!{cmd}"),
            include_in_context: true,
        });
    }
    if let Some(rest) = trimmed.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let head = parts.next()?.to_ascii_lowercase();
        if matches!(head.as_str(), "bash" | "sh")
            && let Some(cmd) = parts.next().map(str::trim).filter(|s| !s.is_empty())
        {
            return Some(DirectBashCommand {
                command: cmd.to_string(),
                display_text: format!("!{cmd}"),
                include_in_context: true,
            });
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedSkillInvocation {
    display_text: String,
    wire_text: String,
}

fn read_installed_skill_markdown(skill: &InstalledSkill) -> Option<(PathBuf, String)> {
    let candidates = [
        skill.path.join("SKILL.md"),
        skill.path.join("skill.md"),
        skill.path.clone(),
    ];
    for path in candidates {
        if path.is_file()
            && let Ok(content) = std::fs::read_to_string(&path)
        {
            const MAX_BYTES: usize = 32 * 1024;
            let trimmed = if content.len() > MAX_BYTES {
                let end = content.floor_char_boundary(MAX_BYTES);
                format!("{}\n…(truncated)…", &content[..end])
            } else {
                content
            };
            return Some((path, trimmed));
        }
    }
    None
}

/// Resolves `/skill:<name> [args]`, `/skill <name> [args]`, and `/<skill-name> [args]`.
/// On OMP ACP, normalizes all forms to `/skill:<name> [args]` so OMP expands the skill
/// natively with zero extra tool turns. On non-OMP backends, expands `SKILL.md` into the
/// outbound prompt while keeping the user transcript bubble concise.
fn resolve_skill_invocation(
    input: &str,
    installed_skills: &[InstalledSkill],
    live_commands: &[AgentSlashCommand],
    agent_kind: AgentKind,
) -> Option<ResolvedSkillInvocation> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let head = parts.next()?.trim();
    let tail = parts.next().map(str::trim).unwrap_or("");

    let (candidate_name, args): (&str, &str) = if let Some(sk) = head
        .strip_prefix("skill:")
        .or_else(|| head.strip_prefix("SKILL:"))
    {
        let sk = sk.trim();
        if sk.is_empty() {
            return None;
        }
        (sk, tail)
    } else if head.eq_ignore_ascii_case("skill") || head.eq_ignore_ascii_case("skills") {
        let mut sub = tail.splitn(2, char::is_whitespace);
        let sk = sub.next()?.trim();
        if sk.is_empty() {
            return None;
        }
        let sub_args = sub.next().map(str::trim).unwrap_or("");
        (sk, sub_args)
    } else {
        // Bare `/<skill-name> [args]` — never shadow a non-skill live slash command or local command.
        if parse_local_slash_command(trimmed).is_some() {
            return None;
        }
        let is_non_skill_live = live_commands
            .iter()
            .any(|c| !c.name.starts_with("skill:") && c.name.eq_ignore_ascii_case(head));
        if is_non_skill_live {
            return None;
        }
        let matches_installed = installed_skills
            .iter()
            .any(|s| s.skill_id.eq_ignore_ascii_case(head) || s.name.eq_ignore_ascii_case(head));
        let matches_live_skill = live_commands.iter().any(|c| {
            c.name
                .strip_prefix("skill:")
                .is_some_and(|n| n.eq_ignore_ascii_case(head))
        });
        if !matches_installed && !matches_live_skill {
            return None;
        }
        (head, tail)
    };

    let matched_installed = installed_skills.iter().find(|s| {
        s.skill_id.eq_ignore_ascii_case(candidate_name)
            || s.name.eq_ignore_ascii_case(candidate_name)
    });
    let matched_live_name = live_commands.iter().find_map(|c| {
        c.name
            .strip_prefix("skill:")
            .filter(|n| n.eq_ignore_ascii_case(candidate_name))
    });
    let canonical_name = matched_live_name
        .or_else(|| matched_installed.map(|s| s.skill_id.as_str()))
        .unwrap_or(candidate_name);

    let normalized = if args.is_empty() {
        format!("/skill:{canonical_name}")
    } else {
        format!("/skill:{canonical_name} {args}")
    };

    if agent_kind == AgentKind::Omp {
        return Some(ResolvedSkillInvocation {
            display_text: normalized.clone(),
            wire_text: normalized,
        });
    }

    if let Some(sk) = matched_installed
        && let Some((skill_path, content)) = read_installed_skill_markdown(sk)
    {
        let wire_text = if args.is_empty() {
            format!(
                "<skill name=\"{canonical_name}\" path=\"{}\">\n{content}\n</skill>\n\nApply the `{canonical_name}` skill.",
                skill_path.display()
            )
        } else {
            format!(
                "<skill name=\"{canonical_name}\" path=\"{}\">\n{content}\n</skill>\n\n{args}",
                skill_path.display()
            )
        };
        return Some(ResolvedSkillInvocation {
            display_text: normalized,
            wire_text,
        });
    }

    Some(ResolvedSkillInvocation {
        display_text: normalized.clone(),
        wire_text: normalized,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LocalSlashAction {
    SwitchToCli,
    SetAcpDefault,
    OpenAgentSwitcher,
    SwitchAgent(AgentKind),
    OpenMcp,
    OpenLayerFs,
    OpenSandbox,
    OpenSettings,
    NewConversation,
    OpenModel,
    OpenContext,
    ToggleTasks,
    OpenDiff,
    OpenHistory,
    ShowSessionInfo,
    ListSkills,
    ShowBashHelp,
    OpenBrowser { url: Option<String>, pip: bool },
    OpenSecretsVault,
    OpenMemory,
    Btw { prompt: Option<String> },
    Handoff(Option<AgentKind>),
}

const LOCAL_SLASH_COMMANDS: &[(&str, &str)] = &[
    ("session", "Browse/resume sessions (`/session`, `/session info`, `/session new`)"),
    ("skill", "List or invoke skills (`/skill:<name>`, `/skill <name>`, or `/<name>`)"),
    ("bash", "Run a shell command directly in this workspace (`!cmd`, `!!cmd`, `/bash cmd`)"),
    ("btw", "Start a floating side thread with forked conversation context"),
    ("handoff", "Hand off this thread brief to another agent (`/handoff [omp|claude|codex|pi|agy]`)"),
    ("browser", "Open built-in browser pane (`/browser [pip] [url]`)"),
    ("vault", "Open encrypted Secrets Vault (passwords, API keys, autofill)"),
    ("memory", "Open Shared OMP Memory synced across all agents"),
    ("agent", "Switch coding agent (OMP, Claude Code, Antigravity, Codex, Pi)"),
    ("claude", "Switch this pane to Claude Code"),
    ("agy", "Switch this pane to Antigravity"),
    ("codex", "Switch this pane to OpenAI Codex"),
    ("pi", "Switch this pane to Pi"),
    ("omp", "Switch this pane to OMP"),
    ("diff", "Open Git Diff pane for working tree & session changes"),
    ("history", "Browse and resume saved OMP agent sessions"),
    ("sandbox", "Configure Agent Permissions & Sandbox"),
    ("mcp", "Open MCP Servers drawer"),
    ("layerfs", "Open LayerFS & Ephemeral Sandbox controls"),
    ("settings", "Open Agent settings"),
    ("cli", "Switch this pane to CLI Terminal"),
    ("acp", "Set default Agent interface to Visual Agent"),
    ("new", "Start a fresh conversation"),
    ("model", "Open Model & Thinking Effort picker"),
    ("context", "Inspect Context Window breakdown"),
    ("tasks", "Toggle Tasks list popover"),
];

fn parse_local_slash_command(input: &str) -> Option<LocalSlashAction> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let cmd = parts.next()?.to_ascii_lowercase();
    let tail = parts.next().map(str::trim).filter(|s| !s.is_empty());
    match cmd.as_str() {
        "session" => match tail.map(str::to_ascii_lowercase).as_deref() {
            None | Some("list") | Some("history") | Some("resume") | Some("switch") => {
                Some(LocalSlashAction::OpenHistory)
            }
            Some("info") | Some("status") => Some(LocalSlashAction::ShowSessionInfo),
            Some("new") | Some("reset") => Some(LocalSlashAction::NewConversation),
            // Let OMP-native subcommands (`/session pin`, `/session unpin`, `/session delete`) pass through.
            Some(_) => None,
        },
        "skill" | "skills" if tail.is_none() => Some(LocalSlashAction::ListSkills),
        "bash" | "sh" if tail.is_none() => Some(LocalSlashAction::ShowBashHelp),
        "btw" => Some(LocalSlashAction::Btw {
            prompt: tail.map(str::to_string),
        }),
        "browser" | "web" => {
            let mut pip = false;
            let mut url = None;
            if let Some(t) = tail {
                let mut toks = t.split_whitespace();
                if let Some(first) = toks.next() {
                    if first.eq_ignore_ascii_case("pip") || first.eq_ignore_ascii_case("--pip") {
                        pip = true;
                        let rem: Vec<&str> = toks.collect();
                        if !rem.is_empty() {
                            url = Some(rem.join(" "));
                        }
                    } else {
                        url = Some(t.to_string());
                    }
                }
            }
            Some(LocalSlashAction::OpenBrowser { url, pip })
        }
        "vault" | "secrets" | "passwords" => Some(LocalSlashAction::OpenSecretsVault),
        "memory" | "memories" => Some(LocalSlashAction::OpenMemory),
        "agent" | "agents" => Some(LocalSlashAction::OpenAgentSwitcher),
        "omp" => Some(LocalSlashAction::SwitchAgent(AgentKind::Omp)),
        "claude" => Some(LocalSlashAction::SwitchAgent(AgentKind::ClaudeCode)),
        "agy" | "antigravity" => Some(LocalSlashAction::SwitchAgent(AgentKind::Antigravity)),
        "codex" => Some(LocalSlashAction::SwitchAgent(AgentKind::Codex)),
        "pi" => Some(LocalSlashAction::SwitchAgent(AgentKind::Pi)),
        "cli" => Some(LocalSlashAction::SwitchToCli),
        "acp" => Some(LocalSlashAction::SetAcpDefault),
        "mcp" => Some(LocalSlashAction::OpenMcp),
        "layerfs" | "isolation" => Some(LocalSlashAction::OpenLayerFs),
        "sandbox" | "permissions" | "permission" => Some(LocalSlashAction::OpenSandbox),
        "settings" | "config" => Some(LocalSlashAction::OpenSettings),
        "new" | "reset" => Some(LocalSlashAction::NewConversation),
        "model" | "models" => Some(LocalSlashAction::OpenModel),
        "context" | "ctx" => Some(LocalSlashAction::OpenContext),
        "tasks" | "todo" | "todos" => Some(LocalSlashAction::ToggleTasks),
        "diff" | "changes" => Some(LocalSlashAction::OpenDiff),
        "handoff" => {
            let target = tail.and_then(|t| match t.to_ascii_lowercase().as_str() {
                "omp" => Some(AgentKind::Omp),
                "claude" | "claudecode" => Some(AgentKind::ClaudeCode),
                "codex" => Some(AgentKind::Codex),
                "pi" => Some(AgentKind::Pi),
                "agy" | "antigravity" => Some(AgentKind::Antigravity),
                _ => None,
            });
            Some(LocalSlashAction::Handoff(target))
        }
        "history" | "sessions" | "resume" => Some(LocalSlashAction::OpenHistory),
        _ => None,
    }
}

fn build_forked_context_from_snapshot(
    snap: &AgentTranscriptState,
    cwd: &std::path::Path,
) -> (String, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut turns = 0usize;
    let mut touched_files: Vec<String> = Vec::new();

    for item in &snap.items {
        match item {
            AgentTranscriptItem::User { text, .. } => {
                turns += 1;
                let clean: String = sanitize_user_message_for_display(text)
                    .trim()
                    .chars()
                    .take(600)
                    .collect();
                if !clean.is_empty() {
                    lines.push(format!("User: {clean}"));
                }
            }
            AgentTranscriptItem::Assistant { text, .. } => {
                let clean: String = text.trim().chars().take(900).collect();
                if !clean.is_empty() {
                    lines.push(format!("Assistant: {clean}"));
                }
            }
            AgentTranscriptItem::Tool(tc) => {
                if let Some(p) = &tc.file_path
                    && !touched_files.contains(p)
                {
                    touched_files.push(p.clone());
                }
            }
            _ => {}
        }
    }

    // Keep the most recent ~16 entries capped around 9,000 chars so the forked thread starts fast.
    let start = lines.len().saturating_sub(16);
    let mut excerpt = String::new();
    for entry in &lines[start..] {
        if excerpt.len() + entry.len() > 9_000 {
            break;
        }
        excerpt.push_str(entry);
        excerpt.push_str("\n\n");
    }

    let files_section = if touched_files.is_empty() {
        String::new()
    } else {
        format!(
            "\nFiles touched in parent thread: {}\n",
            touched_files
                .iter()
                .take(15)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let header = format!(
        "<forked-btw-context workspace=\"{}\" parent_turns=\"{turns}\">\n\
         This is a side-thread (`/btw`) forked from the parent conversation below. \
         Answer concisely using this context without assuming changes were already made unless noted.{files_section}\n\
         {excerpt}</forked-btw-context>",
        cwd.display()
    );
    (header, turns)
}

fn matching_slash_commands(
    input: &str,
    live: &[AgentSlashCommand],
    installed_skills: &[InstalledSkill],
) -> Vec<AgentSlashCommand> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('/') || trimmed.contains('\n') {
        return Vec::new();
    }
    let after_slash = &trimmed[1..];
    // Allow `/skill <query>` space-separated autocomplete for installed skills,
    // while closing autocomplete for normal prompts with arguments.
    let (skills_only, query): (bool, String) = if let Some(rest) = after_slash
        .strip_prefix("skill ")
        .or_else(|| after_slash.strip_prefix("skills "))
    {
        if rest.contains(' ') {
            return Vec::new();
        }
        (true, rest.trim().to_ascii_lowercase())
    } else if after_slash.contains(' ') {
        return Vec::new();
    } else {
        (false, after_slash.to_ascii_lowercase())
    };

    let mut pool: Vec<AgentSlashCommand> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if !skills_only {
        for (n, d) in LOCAL_SLASH_COMMANDS {
            let key = n.to_ascii_lowercase();
            if seen.insert(key) {
                pool.push(AgentSlashCommand {
                    name: (*n).to_string(),
                    description: (*d).to_string(),
                    hint: None,
                });
            }
        }
    }

    let defaults = [
        ("compact", "Compact conversation context window"),
        ("plan", "Toggle Plan Mode"),
        ("clear", "Clear conversation history"),
    ];
    let remote_source: Vec<AgentSlashCommand> = if !live.is_empty() {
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
    for cmd in remote_source {
        if skills_only && !cmd.name.starts_with("skill:") {
            continue;
        }
        let key = cmd.name.to_ascii_lowercase();
        if seen.insert(key) {
            pool.push(cmd);
        }
    }
    // Merge locally discovered OMP/Agents skills so `/skill`, `/skill:<name>`, and
    // `/<skill-name>` autocomplete works immediately across all agent backends.
    for sk in installed_skills {
        let name = format!("skill:{}", sk.skill_id);
        let key = name.to_ascii_lowercase();
        if seen.insert(key) {
            pool.push(AgentSlashCommand {
                name,
                description: sk
                    .description
                    .clone()
                    .unwrap_or_else(|| format!("Invoke {} skill", sk.name)),
                hint: Some("arguments".to_string()),
            });
        }
    }

    if query.is_empty() {
        return pool;
    }

    let bare_query = query.strip_prefix("skill:").unwrap_or(&query);
    let mut scored: Vec<(u8, usize, AgentSlashCommand)> = pool
        .into_iter()
        .enumerate()
        .filter_map(|(idx, cmd)| {
            let lower = cmd.name.to_ascii_lowercase();
            let bare_skill = lower.strip_prefix("skill:");
            let score = if lower == query {
                0
            } else if bare_skill == Some(bare_query) {
                1
            } else if lower.starts_with(&query) {
                2
            } else if bare_skill.is_some_and(|s| s.starts_with(bare_query)) {
                3
            } else if bare_skill.is_some_and(|s| s.contains(bare_query)) {
                4
            } else if lower.contains(&query) {
                5
            } else {
                return None;
            };
            Some((score, idx, cmd))
        })
        .collect();
    scored.sort_by_key(|(score, idx, _)| (*score, *idx));
    scored.into_iter().map(|(_, _, cmd)| cmd).collect()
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

fn extract_suggested_terminal_command(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find("run ") {
        let pos = offset + rel + 4;
        let rest = &text[pos..];
        let mut chars = rest.chars();
        if let Some(quote @ ('\'' | '"' | '`')) = chars.next() {
            let after = &rest[quote.len_utf8()..];
            if let Some(end) = after.find(quote) {
                let candidate = after[..end].trim();
                if !candidate.is_empty()
                    && candidate.len() <= 120
                    && !candidate.contains(['\n', '\r'])
                {
                    return Some(candidate.to_string());
                }
            }
        }
        offset = pos;
    }
    if lower.contains("aws sso login") {
        return Some("aws sso login".to_string());
    }
    None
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

/// Strips markdown headings, list prefixes, emphasis markers, and collapses whitespace into a
/// single trimmed preview line capped cleanly with `…`. Returns `None` for blank/divider lines.
fn clean_trimmed_message_line(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || trimmed
            .chars()
            .all(|c| matches!(c, '-' | '=' | '*' | '_' | '|' | ':' | ' '))
    {
        return None;
    }

    // Strip leading markdown block markers (`#`, `>`, `- `, `* `, `• `, `1. `)
    let mut s = trimmed.trim_start_matches(['#', '>']).trim_start();
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("• "))
    {
        s = rest.trim_start();
    } else if let Some(dot) = s.find(". ")
        && dot > 0
        && dot <= 3
        && s[..dot].bytes().all(|b| b.is_ascii_digit())
    {
        s = s[dot + 2..].trim_start();
    }

    // Collapse bold/italic wrappers and consecutive whitespace into single spaces
    let cleaned = s.replace("**", "").replace("__", "");
    let mut out = String::with_capacity(cleaned.len().min(160));
    let mut prev_ws = false;
    let mut char_count = 0usize;
    const MAX_CHARS: usize = 140;
    let mut truncated = false;
    for ch in cleaned.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !prev_ws {
                if char_count >= MAX_CHARS {
                    truncated = true;
                    break;
                }
                out.push(' ');
                char_count += 1;
                prev_ws = true;
            }
        } else {
            if char_count >= MAX_CHARS {
                truncated = true;
                break;
            }
            out.push(ch);
            char_count += 1;
            prev_ws = false;
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        return None;
    }
    if truncated {
        let mut t = out.trim_end_matches([' ', '.', ',', ';', ':']).to_string();
        t.push('…');
        Some(t)
    } else {
        Some(out)
    }
}

/// Extracts the best single-line trimmed preview from a multi-line subagent message:
/// prefers substantive prose over a bare `# Heading` line when prose follows.
fn extract_trimmed_message_preview(text: &str) -> Option<String> {
    let mut first_heading: Option<String> = None;
    for line in text.lines() {
        let raw_trimmed = line.trim();
        let Some(cleaned) = clean_trimmed_message_line(raw_trimmed) else {
            continue;
        };
        if raw_trimmed.starts_with('#') {
            if first_heading.is_none() {
                first_heading = Some(cleaned);
            }
            continue;
        }
        return Some(cleaned);
    }
    first_heading
}

/// Returns the subagent's latest message trimmed to a clean single-line summary.
/// Prioritizes actual subagent output (`final_output`, latest `recent_output`, `last_intent`)
/// before falling back to tool activity or task prompt.
fn subagent_latest_message_trimmed(w: &AgentSubagentWorker) -> String {
    if w.status == AgentToolStatus::Failed
        && let Some(err) = w.error.as_deref().and_then(extract_trimmed_message_preview)
    {
        return err;
    }
    if let Some(msg) = w
        .final_output
        .as_deref()
        .and_then(extract_trimmed_message_preview)
    {
        return msg;
    }
    if let Some(latest) = w
        .recent_output
        .iter()
        .rev()
        .find_map(|line| clean_trimmed_message_line(line))
    {
        return latest;
    }
    if let Some(intent) = w
        .last_intent
        .as_deref()
        .and_then(extract_trimmed_message_preview)
    {
        return intent;
    }
    if let Some(ct) = w.current_tool.as_deref() {
        let args = w.current_tool_args.as_deref().unwrap_or("");
        if let Some(cleaned) = clean_trimmed_message_line(&format!("{ct} {args}")) {
            return cleaned;
        }
    }
    if let Some(stage) = w.stage.as_deref().and_then(clean_trimmed_message_line)
        && !matches!(
            stage.to_ascii_lowercase().as_str(),
            "starting" | "pending" | "queued"
        )
    {
        return stage;
    }
    extract_trimmed_message_preview(&w.task_prompt).unwrap_or_default()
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

    #[test]
    fn local_slash_commands_parse_and_autocomplete_cleanly() {
        assert_eq!(
            parse_local_slash_command("/cli"),
            Some(LocalSlashAction::SwitchToCli)
        );
        assert_eq!(
            parse_local_slash_command("/acp"),
            Some(LocalSlashAction::SetAcpDefault)
        );
        assert_eq!(
            parse_local_slash_command("/mcp"),
            Some(LocalSlashAction::OpenMcp)
        );
        assert_eq!(
            parse_local_slash_command("/layerfs"),
            Some(LocalSlashAction::OpenLayerFs)
        );
        assert_eq!(
            parse_local_slash_command("/sandbox"),
            Some(LocalSlashAction::OpenSandbox)
        );
        assert_eq!(
            parse_local_slash_command("/permissions"),
            Some(LocalSlashAction::OpenSandbox)
        );
        assert_eq!(
            parse_local_slash_command("/settings"),
            Some(LocalSlashAction::OpenSettings)
        );
        assert_eq!(
            parse_local_slash_command("/btw what does split_tree do?"),
            Some(LocalSlashAction::Btw {
                prompt: Some("what does split_tree do?".to_string())
            })
        );
        assert_eq!(
            parse_local_slash_command("/btw"),
            Some(LocalSlashAction::Btw { prompt: None })
        );
        assert_eq!(
            parse_local_slash_command("/browser pip localhost:3000"),
            Some(LocalSlashAction::OpenBrowser {
                url: Some("localhost:3000".to_string()),
                pip: true
            })
        );
        assert_eq!(
            parse_local_slash_command("/vault"),
            Some(LocalSlashAction::OpenSecretsVault)
        );
        assert_eq!(
            parse_local_slash_command("/memory"),
            Some(LocalSlashAction::OpenMemory)
        );
        assert_eq!(parse_local_slash_command("/compact"), None);

        assert_eq!(
            parse_local_slash_command("/session"),
            Some(LocalSlashAction::OpenHistory)
        );
        assert_eq!(
            parse_local_slash_command("/session info"),
            Some(LocalSlashAction::ShowSessionInfo)
        );
        assert_eq!(
            parse_local_slash_command("/session new"),
            Some(LocalSlashAction::NewConversation)
        );
        assert_eq!(parse_local_slash_command("/session pin"), None);
        assert_eq!(
            parse_local_slash_command("/skill"),
            Some(LocalSlashAction::ListSkills)
        );
        assert_eq!(
            parse_local_slash_command("/skills"),
            Some(LocalSlashAction::ListSkills)
        );
        assert_eq!(parse_local_slash_command("/skill ponytail"), None);
        assert_eq!(
            parse_local_slash_command("/bash"),
            Some(LocalSlashAction::ShowBashHelp)
        );

        let all = matching_slash_commands("/", &[], &[]);
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        for expected in [
            "session", "skill", "bash", "sandbox", "mcp", "layerfs", "settings", "cli", "acp",
            "compact",
        ] {
            assert!(names.contains(&expected), "missing /{expected} in {names:?}");
        }
        let filtered = matching_slash_commands("/lay", &[], &[]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "layerfs");
    }

    #[test]
    fn direct_bash_and_skill_slash_invocations_parse_cleanly() {
        assert_eq!(
            parse_direct_bash_command("!git status"),
            Some(DirectBashCommand {
                command: "git status".to_string(),
                display_text: "!git status".to_string(),
                include_in_context: true,
            })
        );
        assert_eq!(
            parse_direct_bash_command("!!ls -la"),
            Some(DirectBashCommand {
                command: "ls -la".to_string(),
                display_text: "!!ls -la".to_string(),
                include_in_context: false,
            })
        );
        assert_eq!(
            parse_direct_bash_command("/bash echo hi"),
            Some(DirectBashCommand {
                command: "echo hi".to_string(),
                display_text: "!echo hi".to_string(),
                include_in_context: true,
            })
        );
        assert_eq!(parse_direct_bash_command("!"), None);
        assert_eq!(parse_direct_bash_command("!!   "), None);
        assert_eq!(parse_direct_bash_command("hello world"), None);

        let skills = vec![InstalledSkill {
            skill_id: "ponytail".to_string(),
            name: "ponytail".to_string(),
            description: Some("Smallest change senior dev mode".to_string()),
            source: None,
            path: PathBuf::from("/tmp/nonexistent-ponytail"),
            location: term_core::InstalledSkillLocation::OmpGlobal,
        }];
        let live = vec![AgentSlashCommand {
            name: "compact".to_string(),
            description: "Compact context".to_string(),
            hint: None,
        }];

        // Autocomplete matches bare `/ponytail`, `/skill pon`, and `/skill:pon`.
        let m1 = matching_slash_commands("/ponytail", &live, &skills);
        assert_eq!(m1.first().map(|c| c.name.as_str()), Some("skill:ponytail"));
        let m2 = matching_slash_commands("/skill pon", &live, &skills);
        assert_eq!(m2.first().map(|c| c.name.as_str()), Some("skill:ponytail"));
        let m3 = matching_slash_commands("/skill:pon", &live, &skills);
        assert_eq!(m3.first().map(|c| c.name.as_str()), Some("skill:ponytail"));

        // OMP invocation normalizes `/ponytail`, `/skill ponytail`, and `/skill:ponytail`.
        for raw in [
            "/ponytail fix bug",
            "/skill ponytail fix bug",
            "/skill:ponytail fix bug",
        ] {
            let res = resolve_skill_invocation(raw, &skills, &live, AgentKind::Omp)
                .expect("should resolve skill");
            assert_eq!(res.wire_text, "/skill:ponytail fix bug");
            assert_eq!(res.display_text, "/skill:ponytail fix bug");
        }
        // Does not shadow regular live commands.
        assert!(resolve_skill_invocation("/compact", &skills, &live, AgentKind::Omp).is_none());

        // Non-OMP backends inline SKILL.md into wire_text while keeping display_text concise.
        let tmp_dir = std::env::temp_dir().join(format!(
            "termemu-skill-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let skill_md = tmp_dir.join("SKILL.md");
        std::fs::write(&skill_md, "# Ponytail\nSmallest change possible.\n")
            .expect("write temp SKILL.md");
        let skills_disk = vec![InstalledSkill {
            skill_id: "ponytail".to_string(),
            name: "ponytail".to_string(),
            description: Some("Smallest change".to_string()),
            source: None,
            path: tmp_dir.clone(),
            location: term_core::InstalledSkillLocation::OmpGlobal,
        }];
        let res_claude = resolve_skill_invocation(
            "/ponytail tidy fn",
            &skills_disk,
            &live,
            AgentKind::ClaudeCode,
        )
        .expect("should inline SKILL.md for non-OMP");
        assert_eq!(res_claude.display_text, "/skill:ponytail tidy fn");
        assert!(res_claude.wire_text.contains("Smallest change possible."));
        assert!(res_claude.wire_text.contains("tidy fn"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn summarize_work_group_formats_semantic_counts() {
        let mk = |cat: AgentToolCategory| {
            AgentTranscriptItem::Tool(AgentToolCall {
                call_id: "c".into(),
                name: "t".into(),
                mcp_server: None,
                mcp_tool: None,
                category: cat,
                title: "t".into(),
                intent: None,
                status: AgentToolStatus::Completed,
                input_json: String::new(),
                output_text: String::new(),
                terminal_output: String::new(),
                exit_code: None,
                language: None,
                file_path: None,
                diff: None,
                extra_diffs: Vec::new(),
                sources: Vec::new(),
                match_count: None,
                started_ms: 0,
                duration_ms: None,
                expanded: false,
            })
        };
        let run = vec![
            mk(AgentToolCategory::Read),
            mk(AgentToolCategory::Read),
            mk(AgentToolCategory::Read),
            mk(AgentToolCategory::Read),
            mk(AgentToolCategory::Edit),
            mk(AgentToolCategory::Edit),
            mk(AgentToolCategory::Shell),
        ];
        assert_eq!(
            summarize_work_group(&run),
            "Read 4 files, edited 2 files, ran 1 command"
        );
    }

    #[test]
    fn build_transcript_row_specs_keeps_trailing_running_tool_unfolded() {
        let mk = |id: &str, cat: AgentToolCategory, status: AgentToolStatus| {
            AgentTranscriptItem::Tool(AgentToolCall {
                call_id: id.into(),
                name: "t".into(),
                mcp_server: None,
                mcp_tool: None,
                category: cat,
                title: id.into(),
                intent: None,
                status,
                input_json: String::new(),
                output_text: String::new(),
                terminal_output: String::new(),
                exit_code: None,
                language: None,
                file_path: None,
                diff: None,
                extra_diffs: Vec::new(),
                sources: Vec::new(),
                match_count: None,
                started_ms: 0,
                duration_ms: None,
                expanded: false,
            })
        };
        let items = vec![
            AgentTranscriptItem::User {
                id: "u1".into(),
                text: "fix bug".into(),
                images: Vec::new(),
                timestamp_ms: 1,
            },
            mk("r1", AgentToolCategory::Read, AgentToolStatus::Completed),
            mk("r2", AgentToolCategory::Edit, AgentToolStatus::Completed),
            mk("r3", AgentToolCategory::Shell, AgentToolStatus::Running),
        ];
        let (rows, turns) = build_transcript_row_specs(&items, true, true, true);
        assert_eq!(turns.get(&0).copied(), Some(0));
        assert!(matches!(
            rows.get(1),
            Some(TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 3,
                is_finished: false,
                ..
            })
        ));
        assert!(matches!(
            rows.get(2),
            Some(TranscriptRowSpec::Item { item_idx: 3, .. })
        ));
    }

    #[test]
    fn extract_active_mention_query_detects_word_boundary() {
        assert_eq!(
            extract_active_mention_query("check @diff"),
            Some((6, "diff".to_string()))
        );
        assert_eq!(extract_active_mention_query("@src/main"), Some((0, "src/main".to_string())));
        assert_eq!(extract_active_mention_query("foo@bar.com"), None);
        assert_eq!(extract_active_mention_query("hello @diff world"), None);
    }

    #[test]
    fn compute_minimal_row_diff_preserves_prefix_and_suffix_for_splice() {
        let old = vec![1, 2, 3, 99];
        let new = vec![1, 2, 10, 11, 99];
        let (prefix, suffix) = compute_minimal_row_diff(&old, &new);
        assert_eq!((prefix, suffix), (2, 1));
        assert_eq!(prefix..(old.len() - suffix), 2..3);
        assert_eq!(new.len() - prefix - suffix, 2);

        // Identical slices produce empty middle range
        let (p2, s2) = compute_minimal_row_diff(&old, &old);
        assert_eq!(p2, old.len());
        assert_eq!(s2, 0);
    }

    #[test]
    fn plan_transcript_row_diff_avoids_splice_on_in_place_group_growth_and_fold_in() {
        let user = TranscriptRowSpec::Item {
            item_idx: 0,
            turn_idx: 0,
        };
        let pad = TranscriptRowSpec::BottomPad;

        // 1. In-place FoldedWorkGroup growth (same row count): NO splice, remeasure in place.
        let old_grow = vec![
            user.clone(),
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 4,
                is_finished: false,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let new_grow = vec![
            user.clone(),
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 5,
                is_finished: true,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let plan_grow = plan_transcript_row_diff(&old_grow, &new_grow);
        assert_eq!(plan_grow.prefix, 1);
        assert_eq!(plan_grow.suffix, 1);
        assert_eq!(plan_grow.splice, None);
        assert_eq!(plan_grow.remeasure_ranges, vec![1..2]);

        // 2. Trailing live tool folds into existing FoldedWorkGroup:
        //    [User, FWG(1..5), Item(5), BottomPad] -> [User, FWG(1..6), BottomPad]
        //    Preserves row 1 in-place via remeasure and splices only the removed row 2.
        let old_fold = vec![
            user.clone(),
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 5,
                is_finished: false,
                turn_idx: 0,
            },
            TranscriptRowSpec::Item {
                item_idx: 5,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let new_fold = vec![
            user.clone(),
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 6,
                is_finished: true,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let plan_fold = plan_transcript_row_diff(&old_fold, &new_fold);
        assert_eq!(plan_fold.prefix, 1);
        assert_eq!(plan_fold.suffix, 1);
        assert_eq!(plan_fold.splice, Some((2..3, 0)));
        assert_eq!(plan_fold.remeasure_ranges, vec![1..2]);

        // 3. Fold-in plus newly appended trailing item:
        //    [User, FWG(1..5), Item(5), BottomPad] -> [User, FWG(1..6), Item(6), Item(7), BottomPad]
        let new_fold_append = vec![
            user.clone(),
            TranscriptRowSpec::FoldedWorkGroup {
                start_idx: 1,
                end_idx: 6,
                is_finished: false,
                turn_idx: 0,
            },
            TranscriptRowSpec::Item {
                item_idx: 6,
                turn_idx: 0,
            },
            TranscriptRowSpec::Item {
                item_idx: 7,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let plan_fold_append = plan_transcript_row_diff(&old_fold, &new_fold_append);
        assert_eq!(plan_fold_append.splice, Some((2..3, 2)));
        assert_eq!(plan_fold_append.remeasure_ranges, vec![1..4]);

        // 4. Surviving GroupedReads absorbs trailing read item without splicing row 1.
        let old_reads = vec![
            user.clone(),
            TranscriptRowSpec::GroupedReads {
                start_idx: 2,
                end_idx: 4,
                turn_idx: 0,
            },
            TranscriptRowSpec::Item {
                item_idx: 4,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let new_reads = vec![
            user.clone(),
            TranscriptRowSpec::GroupedReads {
                start_idx: 2,
                end_idx: 5,
                turn_idx: 0,
            },
            pad.clone(),
        ];
        let plan_reads = plan_transcript_row_diff(&old_reads, &new_reads);
        assert_eq!(plan_reads.splice, Some((2..3, 0)));
        assert_eq!(plan_reads.remeasure_ranges, vec![1..2]);

        // 5. Pure append without surviving group splices at end and remeasures only new row.
        let old_append = vec![user.clone(), pad.clone()];
        let new_append = vec![
            user,
            TranscriptRowSpec::Item {
                item_idx: 1,
                turn_idx: 0,
            },
            pad,
        ];
        let plan_append = plan_transcript_row_diff(&old_append, &new_append);
        assert_eq!(plan_append.splice, Some((1..1, 1)));
        assert_eq!(plan_append.remeasure_ranges, vec![1..2]);
    }

    #[test]
    fn prompt_rail_sampling_caps_long_histories_and_keeps_active_turn() {
        assert_eq!(sample_prompt_rail_indices(0, 0, 40), Vec::<usize>::new());
        assert_eq!(sample_prompt_rail_indices(5, 2, 40), vec![0, 1, 2, 3, 4]);
        let sampled = sample_prompt_rail_indices(200, 73, 40);
        assert!(sampled.len() <= 41);
        assert_eq!(sampled.first().copied(), Some(0));
        assert_eq!(sampled.last().copied(), Some(199));
        assert!(sampled.contains(&73));
    }

    #[test]
    fn subagent_latest_message_trimmed_prefers_latest_message_over_tool_and_strips_markdown() {
        let mut worker = AgentSubagentWorker {
            id: "audit-1".to_string(),
            parent_call_id: "call-1".to_string(),
            agent_role: "scout".to_string(),
            status: AgentToolStatus::Running,
            description: "Legacy TermEmu UI Auditor".to_string(),
            task_prompt: "Audit the legacy UI files.".to_string(),
            resolved_model: None,
            resolved_thinking: None,
            stage: Some("Running".to_string()),
            completion_percent: Some(50),
            last_intent: Some("Scanning shell.rs".to_string()),
            current_tool: Some("grep".to_string()),
            current_tool_args: Some("render_header".to_string()),
            recent_tools: Vec::new(),
            recent_output: vec![
                "First line".to_string(),
                "```rust".to_string(),
                "   **Audit complete** and structured engineering report sent to main agent.   "
                    .to_string(),
                "---".to_string(),
            ],
            final_output: None,
            error: None,
            tool_count: 64,
            requests: 4,
            tokens: 1000,
            context_tokens: 500,
            context_window: 200_000,
            cost_usd: 0.01,
            duration_ms: 244_000,
            is_async: false,
        };

        // Running subagent with recent_output shows its latest trimmed message, not current_tool.
        assert_eq!(
            subagent_latest_message_trimmed(&worker),
            "Audit complete and structured engineering report sent to main agent."
        );

        // Completed subagent skips markdown heading when prose follows.
        worker.status = AgentToolStatus::Completed;
        worker.final_output = Some(
            "## Summary\n\nCompleted the read-only audit of installed `omp v19.8.14`.\n".to_string(),
        );
        assert_eq!(
            subagent_latest_message_trimmed(&worker),
            "Completed the read-only audit of installed `omp v19.8.14`."
        );

        // Overlong messages truncate cleanly with ellipsis.
        worker.final_output = Some("a ".repeat(120));
        let long = subagent_latest_message_trimmed(&worker);
        assert!(long.ends_with('…'));
        assert!(long.chars().count() <= 141);
    }

    #[test]
    fn infer_provider_meta_preserves_distinct_providers_for_same_model_family() {
        let (v_key, v_name, _, _) = infer_provider_meta("google-vertex/gemini-4-neon");
        let (h_key, h_name, _, _) = infer_provider_meta("heliumgo/gemini-4-neon");
        let (o_key, o_name, _, _) = infer_provider_meta("openrouter/google/gemini-2.5-pro");
        let (g_key, g_name, _, _) = infer_provider_meta("gemini-2.5-pro");

        assert_eq!(v_key, "google-vertex");
        assert_eq!(v_name, "Vertex AI");
        assert_eq!(h_key, "heliumgo");
        assert_eq!(h_name, "Heliumgo");
        assert_eq!(o_key, "openrouter");
        assert_eq!(o_name, "OpenRouter");
        assert_eq!(g_key, "google");
        assert_eq!(g_name, "Google");
        assert_ne!(v_key, h_key);
    }

    #[test]
    fn extract_suggested_terminal_command_finds_run_directives() {
        assert_eq!(
            extract_suggested_terminal_command(
                "AWS SSO token for https://d-90663b5b92.awsapps.com/start has expired. Run 'aws sso login' to refresh."
            ),
            Some("aws sso login".to_string())
        );
        assert_eq!(
            extract_suggested_terminal_command("Auth failed. Please run `gcloud auth login`."),
            Some("gcloud auth login".to_string())
        );
        assert_eq!(
            extract_suggested_terminal_command("Network timeout while contacting provider."),
            None
        );
    }

    #[test]
    fn resolve_irc_worker_id_strips_role_and_subpath() {
        assert_eq!(
            resolve_irc_worker_id("RichBlocksScrollFix (task)"),
            "RichBlocksScrollFix"
        );
        assert_eq!(
            resolve_irc_worker_id("RichBlocksScrollFix/effort"),
            "RichBlocksScrollFix"
        );
        assert_eq!(
            resolve_irc_worker_id("RichBlocksScrollFix/model"),
            "RichBlocksScrollFix"
        );
        assert_eq!(resolve_irc_worker_id("WorkerA"), "WorkerA");
    }

    #[test]
    fn irc_write_tool_is_excluded_from_foldable_work_group() {
        let make_tool = |name: &str, file_path: Option<&str>| {
            AgentTranscriptItem::Tool(AgentToolCall {
                call_id: "tc-1".to_string(),
                name: name.to_string(),
                mcp_server: None,
                mcp_tool: None,
                category: AgentToolCategory::Edit,
                title: "Write".to_string(),
                intent: None,
                status: AgentToolStatus::Completed,
                input_json: String::new(),
                output_text: String::new(),
                terminal_output: String::new(),
                exit_code: None,
                language: None,
                file_path: file_path.map(str::to_string),
                diff: None,
                extra_diffs: Vec::new(),
                sources: Vec::new(),
                match_count: None,
                started_ms: 0,
                duration_ms: None,
                expanded: false,
            })
        };

        assert!(!is_foldable_work_item(&make_tool(
            "write",
            Some("agent://WorkerA")
        )));
        assert!(!is_foldable_work_item(&make_tool(
            "Write",
            Some("agent://WorkerA/effort")
        )));
        assert!(is_foldable_work_item(&make_tool(
            "write",
            Some("src/main.rs")
        )));
    }
}
