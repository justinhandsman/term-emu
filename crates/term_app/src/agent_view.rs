mod history_picker;
use history_picker::HistoryPicker;

use crate::components::agent_customize_drawer::render_agent_customize_drawer;
use crate::components::markdown::{CodeBlock, MarkdownRenderOptions, normalize_svg_for_gpui};
use crate::components::pi_modals::{
    filter_available_models, filter_providers, provider_accent_color,
    render_anchored_model_picker_popover, render_context_breakdown_modal, render_model_role_picker,
    render_provider_brand_icon, render_provider_picker_modal, render_usage_analytics_modal,
};
use crate::components::{MarkdownView, SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{
    ControlSize, HighlightKind, Sizing as _, Theme as BezelTheme, content_shadows, frame_shadows,
};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Controls as _, Scaffolding as _,
    Status as _, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClipboardItem, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, FontStyle, FontWeight, Hsla, Image, ImageFormat,
    InteractiveElement, IntoElement, KeyDownEvent, LineCap, LineJoin, MouseButton, ObjectFit,
    ParentElement, PathBuilder, PathStyle, PathPromptOptions, Render, ScrollDelta, ScrollEvent,
    ScrollHandle, SharedString, StatefulInteractiveElement, StrokeOptions, Styled, StyledImage,
    StyledText, Subscription, Task, TextRun, Window, canvas, div, font, img, point,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;
use term_core::history::{
    ThreadRecap, Uuid, build_thread_recap, export_transcript_markdown, format_transcript_markdown,
};
use term_core::{
    AgentBackend, AgentComposerShape, AgentConfigDiscovery, AgentConfigKind, AgentConfigScope,
    AgentContextLineMode, AgentDiffStyle, AgentEffort, AgentEmptyHeroStyle, AgentHarnessSettings,
    AgentHeaderStyle, AgentImageAttachment, AgentLayoutDensity, AgentMode, AgentModelPickerStyle,
    AgentMotionMode, AgentPermissionPrompt, AgentProtocolMode, AgentRunStatus, AgentRunner,
    AgentStatusLinePreset, AgentSubagentSummary, AgentSurfaceConfig, AgentThinkingStyle,
    AgentToolDisplayMode, AgentTranscriptState, AgentWorkerKind, AgentWorkerStep,
    CheckpointDiffSummary,
    DetectedAgent, DiffLine, DiffLineKind, DiscoveredAgentConfig, EffectiveAgentTransport, PaneId,
    PiAvailableModel,
    PiCompactionStatus, PiDoubleEscapeAction, PiExtensionUiMethod, PiExtensionUiRequest,
    PiQueueKind, PiQueueMode, PiQueuedMessage, PiQuietStartup, PiResourceDiscovery, PiRetryStatus,
    PiSettings, PiSettingsCategory, PiThinkingLevel, PlanStep, PlanStepStatus,
    SessionHistoryEntry, SyntaxKind, TermEmuAppBridge, ThinkingVisibility, ToolCallMetadata,
    ToolCallStatus,
    ToolCategory, ToolInlineDiff, TranscriptItem, TurnCheckpoint, UserBubbleAlignment,
    UserBubbleStyle, WordDiffSegment, auto_title_from_items, capture_turn_checkpoint,
    classify_session_bucket, compute_context_breakdown,
    compute_usage_report, compute_word_diff,
    delete_session_history, detect_available_backends_with_config, detect_git_context,
    discover_agent_configs, discover_pi_resources,
    fallback_pi_available_models, find_pi_model_catalog_entry, fun_agent_session_name,
    fuzzy_score_path, history_dir,
    index_project_files, is_supported_image_path, list_session_history_summaries as list_session_history, load_session_history,
    now_unix_ms,
    pair_split_diff_rows, parse_bang_bash_command, pi_provider_display_name,
    prepare_image_attachment_from_path,
    resolve_agent_binary_with_config, resolve_effective_transport, restore_turn_checkpoint,
    save_pasted_screenshot_bytes,
    summarize_pi_providers, summarize_since_checkpoint, toggle_pin_session, tokenize_code_line,
    upsert_session_history,
};

static AGENT_SHELL_SYNTAX_INIT: Once = Once::new();

fn ensure_agent_shell_syntax_grammars() {
    AGENT_SHELL_SYNTAX_INIT.call_once(bezel_syntax::grammars::install);
}

const AGENT_DRAWER_OVERLAY_WIDTH_PX: f32 = 840.0;
#[cfg(test)]
const AGENT_COMPACT_HEADER_WIDTH_PX: f32 = 600.0;
const AGENT_COMPACT_COMPOSER_WIDTH_PX: f32 = 560.0;
const CONFIG_WIDTH: f32 = 300.0;

fn inline_drawer_width(overlay: bool, config: bool) -> f32 {
    if !overlay && config { CONFIG_WIDTH } else { 0.0 }
}

// The anchored picker is 452 px wide with a 440 px maximum height above the composer.
fn fits_anchored_picker(width: f32, height: f32) -> bool {
    width >= 500.0 && height >= 560.0
}

const COLUMN_MAX_W: f32 = 760.0;

fn composer_max_width(surface: &AgentSurfaceConfig) -> Option<f32> {
    let width = surface.transcript_width.max_width_px();
    if surface.composer_shape == AgentComposerShape::FloatingPill {
        width.map(|w| w.min(COLUMN_MAX_W))
    } else {
        width
    }
}

// A floating composer can carry status details on the meter itself. Keep the
// dedicated strip for Powerline and when there isn't room for a usable meter.
fn uses_inline_meter(surface: &AgentSurfaceConfig, room: bool, meter_visible: bool) -> bool {
    room && meter_visible
        && surface.composer_shape == AgentComposerShape::FloatingPill
        && surface.status_line_preset != AgentStatusLinePreset::Powerline
}

const TOP_BAR_H: f32 = 36.0;
const MAX_PENDING_IMAGE_ATTACHMENTS: usize = 8;

fn image_limit_message(skipped: usize) -> String {
    let noun = if skipped == 1 { "image" } else { "images" };
    format!(
        "Skipped {skipped} {noun}. Limit: {MAX_PENDING_IMAGE_ATTACHMENTS} images per message. Remove an image or send another message."
    )
}

fn merge_image_attachments(
    pending: &mut Vec<AgentImageAttachment>,
    prepared: impl IntoIterator<Item = AgentImageAttachment>,
    errors: &[String],
) -> Option<(NoticeTone, String)> {
    // Check the live list: another paste or drop may have finished during preparation.
    let mut seen: HashSet<_> = pending.iter().map(|att| att.path.clone()).collect();
    let mut skipped = 0;
    for att in prepared {
        if !seen.insert(att.path.clone()) {
            continue;
        }
        if pending.len() >= MAX_PENDING_IMAGE_ATTACHMENTS {
            skipped += 1;
        } else {
            pending.push(att);
        }
    }

    let limit = (skipped > 0).then(|| image_limit_message(skipped));
    if let Some(first) = errors.first() {
        let failure = if errors.len() == 1 {
            format!("Failed to attach image: {first}")
        } else {
            format!("Failed to attach {} images. First error: {first}", errors.len())
        };
        let message = match limit {
            Some(limit) => format!("{limit} {failure}"),
            None => failure,
        };
        Some((NoticeTone::Danger, message))
    } else {
        limit.map(|message| (NoticeTone::Warning, message))
    }
}
const MAX_ARTIFACT_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;

const SLASH_COMMANDS: &[(&str, &str, bool)] = &[
    ("/customize", "Open live Customize Agent Surface drawer", true),
    ("/settings", "Open Coding Agent settings", true),
    ("/context", "Inspect live Context Window breakdown", true),
    ("/usage", "View Usage analytics & 52-week activity heatmap", true),
    ("/model", "Switch active model, role & thinking level", true),
    ("/provider", "Switch AI provider & inspect live models", true),
    ("/login ", "Sign in to a provider in terminal (e.g. /login openai-codex)", false),
    ("/attach", "Attach screenshots or images", true),
    ("/diff", "Open unified Git Diff viewer", true),
    ("/scm", "Open the Git panel", true),
    ("/commit", "Stage and commit changes in Git", true),
    ("/compact", "Summarize & compact conversation context", true),
    ("/recap", "Toggle local Thread Recap summary card", true),
    ("/export", "Export transcript to Markdown & clipboard", true),
    ("/clear", "Start a new chat in a separate tab", true),
    ("/new", "Start a brand-new agent session", true),
    ("/history", "Search chat history", true),
    ("/stop", "Stop the active agent turn", true),
];

const EMPTY_SUGGESTIONS: &[(&str, &str)] = &[
    (
        "Explain architecture",
        "Explain the high-level architecture of this repository, its main crates/modules, and how data flows between them.",
    ),
    (
        "Review uncommitted diff",
        "Review the current uncommitted git diff in this repository. Highlight any bugs, edge cases, or improvements.",
    ),
    (
        "Fix failing tests",
        "Run the test suite, diagnose any failing tests or warnings, and propose a clean fix.",
    ),
];

fn backend_session_id(id: &str) -> Option<String> {
    (!id.starts_with("agent-") && !id.trim().is_empty()).then(|| id.to_owned())
}

enum HistoryOp {
    Refresh,
    Upsert(Box<SessionHistoryEntry>, Option<String>, bool),
    TogglePin(String),
    Delete(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTone {
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone)]
enum CompletionKind {
    Slash {
        command: String,
        description: String,
    },
    File {
        rel_path: String,
    },
}

#[derive(Debug, Clone)]
struct CompletionCandidate {
    kind: CompletionKind,
    insert_value: String,
    run_on_enter: bool,
}

struct TranscriptFindState {
    open: bool,
    input: Entity<TextInput>,
    active_match_idx: usize,
    matches: Vec<Uuid>,
    match_ids: HashSet<Uuid>,
}

impl TranscriptFindState {
    fn refresh(&mut self, items: &[TranscriptItem], cx: &App) {
        if !self.open { return; }
        self.matches = find_transcript_matches(items, self.input.read(cx).value());
        self.match_ids.clear();
        self.match_ids.extend(self.matches.iter().copied());
        self.active_match_idx = self.active_match_idx.min(self.matches.len().saturating_sub(1));
    }
}

#[derive(Debug, Clone)]
pub enum AgentViewEvent {
    Focused(PaneId),
    RefreshLiveChats,
    OpenChat {
        cwd: PathBuf,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        session_id: Option<String>,
    },
    OpenDiff(PathBuf),
    OpenScm(PathBuf),
    OpenFile(PathBuf),
    OpenSettings(PiSettingsCategory),
    UpdateAgentConfig(Box<term_core::AgentHarnessSettings>),
    UpdateAgentSurface(AgentSurfaceConfig),
    SwitchToTerminal(PaneId),
    RunInTerminal {
        label: String,
        command: String,
    },
    StateChanged {
        pane_id: PaneId,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        session_id: Option<String>,
        running: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedArtifact {
    title: String,
    version: Option<String>,
    format: String,
    file_path: Option<PathBuf>,
    inline_content: Option<String>,
}

#[derive(Debug, Clone)]
enum ArtifactLoadState {
    Loading,
    Loaded(Vec<u8>),
    Failed(String),
}

fn composer_placeholder_for_backend(backend: AgentBackend) -> String {
    format!("Ask {}…  / commands, @ files", backend.short_label())
}

struct LaunchInput {
    kind: PiQueueKind,
    text: String,
    attachments: Vec<AgentImageAttachment>,
}

struct PendingLaunch {
    _capture: Task<()>,
    prompt: String,
    attachments: Vec<AgentImageAttachment>,
    inputs: Vec<LaunchInput>,
}

pub struct AgentView {
    pub pane_id: PaneId,
    pub cwd: PathBuf,
    pub backend: AgentBackend,
    pub mode: AgentMode,
    pub effort: AgentEffort,
    protocol_override: Option<AgentProtocolMode>,
    git_branch: Option<String>,
    detected: Vec<DetectedAgent>,
    runner: Arc<AgentRunner>,
    app_bridge: Option<Arc<TermEmuAppBridge>>,
    last_checkpoint: Option<TurnCheckpoint>,
    checkpoint_summary: Option<CheckpointDiffSummary>,
    checkpoint_notice: Option<(NoticeTone, String)>,
    error_banner: Option<String>,
    pub composer_input: Entity<TextArea>,
    pending_attachments: Vec<AgentImageAttachment>,
    header_runtime_popup: Popup<()>,
    composer_mode_popup: Popup<()>,
    composer_todo_popup: Popup<()>,
    context_modal_open: bool,
    usage_modal_open: bool,
    usage_details_tab: bool,
    usage_updated_ms: u64,
    model_picker_open: bool,
    model_picker_provider_filter: Option<String>,
    model_picker_was_open_on_down: bool,
    model_picker_search_input: Entity<TextInput>,
    pi_model_picker_selected: usize,
    customize_drawer_open: bool,
    surface_config: AgentSurfaceConfig,
    provider_picker_open: bool,
    provider_picker_search_input: Entity<TextInput>,
    pi_provider_picker_selected: usize,
    stock_pi: bool,
    available_models: Vec<PiAvailableModel>,
    models_loading: bool,
    models_live_discovered: bool,
    /// This conversation's (provider, model ID), independent of the defaults for new chats.
    pub(crate) chat_model: Option<(String, String)>,
    discovered_active_thinking: Option<PiThinkingLevel>,
    model_override_active: bool,
    thinking_override_active: bool,
    pane_width_px: Rc<Cell<f32>>,
    pane_height_px: Rc<Cell<f32>>,
    history_open: bool,
    history_entries: Vec<SessionHistoryEntry>,
    live_history: Vec<SessionHistoryEntry>,
    history_picker: HistoryPicker,
    history_session_id: String,
    restoring: bool,
    last_saved_ms: u64,
    pending_save: Option<u64>,
    last_session_id: Option<String>,
    render_snapshot: Option<AgentTranscriptState>,
    history_op_tx: smol::channel::Sender<HistoryOp>,
    find: TranscriptFindState,
    recap_open: bool,
    recap_copied: bool,
    config_drawer_open: bool,
    config_drawer_scroll: ScrollHandle,
    config_discovery: AgentConfigDiscovery,
    config_loading: bool,
    skill_commands: Vec<(String, String)>,
    pi_resources: PiResourceDiscovery,
    pi_resources_loading: bool,
    pi_ui_input: Entity<TextArea>,
    pi_ui_active_request_id: Option<String>,
    pi_ui_select_index: usize,
    dismissed_pi_ui_ids: HashSet<String>,
    dismissed_compaction_sig: Option<String>,
    worker_item_toggles: HashSet<Uuid>,
    expanded_fold_groups: HashSet<Uuid>,
    all_tools_expanded: bool,
    pending_handoff: Option<(AgentBackend, AgentBackend)>,
    workspace_files: Vec<String>,
    completion_selected_idx: usize,
    completion_dismissed: bool,
    copied_item_key: Option<u64>,
    artifact_cache: HashMap<PathBuf, ArtifactLoadState>,
    artifact_source_view: HashSet<Uuid>,
    inspected_worker_id: Option<String>,
    worker_scroll_handle: ScrollHandle,
    worker_dock_collapsed: Option<bool>,
    had_live_workers: bool,
    worker_history: bool,
    worker_bento_scroll_handle: ScrollHandle,
    worker_dock_scroll_handle: ScrollHandle,
    scroll_handle: ScrollHandle,
    transcript_window: TranscriptWindow,
    rendered_item_child_indices: Rc<RefCell<HashMap<Uuid, usize>>>,
    pub focus_handle: FocusHandle,
    last_item_count: usize,
    last_tail_len: usize,
    was_running: bool,
    _wakeup_task: Task<()>,
    _elapsed_tick_task: Option<Task<()>>,
    _checkpoint_task: Option<Task<()>>,
    launch: RefCell<Option<PendingLaunch>>,
    _files_index_task: Option<Task<()>>,
    _config_discovery_task: Option<Task<()>>,
    _pi_resources_task: Option<Task<()>>,
    _models_task: Option<Task<()>>,
    _copy_feedback_task: Option<Task<()>>,
    _export_task: Option<Task<()>>,
    _recap_copy_task: Option<Task<()>>,
    _history_worker_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AgentViewEvent> for AgentView {}

impl Focusable for AgentView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AgentView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pane_id: PaneId,
        cwd: PathBuf,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        initial_session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let composer_placeholder = composer_placeholder_for_backend(backend);
        let composer_input = cx.new(|cx| {
            TextArea::new(composer_placeholder, cx)
                .frameless(true)
                .submit_mode(SubmitMode::Enter)
                .with_font_size(px(13.5))
                .min_height(px(30.0))
                .max_height(px(164.0))
        });
        let find_input =
            cx.new(|cx| TextInput::new("Find in conversation…", cx).with_font_size(px(12.0)));
        let pi_ui_input = cx.new(|cx| {
            TextArea::new("Type your answer…", cx)
                .frameless(true)
                .submit_mode(SubmitMode::Enter)
                .with_font_size(px(12.5))
                .min_height(px(34.0))
                .max_height(px(140.0))
        });
        let model_picker_search_input =
            cx.new(|cx| TextInput::new("Search, @ for roles…", cx).with_font_size(px(12.0)));
        let provider_picker_search_input =
            cx.new(|cx| TextInput::new("Filter providers…", cx).with_font_size(px(12.0)));

        let (tx, rx) = smol::channel::bounded::<()>(1);
        let wakeup_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.try_send(());
        });
        let initial_session_id = initial_session_id.filter(|id| !id.trim().is_empty());
        let history_session_id = initial_session_id.clone()
            .unwrap_or_else(|| format!("agent-{pane_id}-{}", now_unix_ms()));
        let runner = Arc::new(AgentRunner::new(None, wakeup_cb));
        let scroll_handle = ScrollHandle::new();
        let runner_for_task = Arc::clone(&runner);
        let restore_id = initial_session_id.clone();

        let wakeup_task = cx.spawn_in(window, async move |this, cx| {
            // A new pane owns this runner exclusively. Hydrate it before processing its
            // wake channel, so no empty snapshot can race a restore or start a turn.
            if let Some(id) = restore_id {
                let target = Arc::clone(&runner_for_task);
                let restored = cx.background_executor().spawn(async move {
                    let entry = load_session_history(&history_dir(), &id)
                        .filter(|entry| !entry.items.is_empty())?;
                    target.load_history_snapshot_with_plan(
                        backend_session_id(&id), entry.items, entry.turn_count,
                        entry.total_cost_usd, entry.plan_steps,
                    );
                    Some((target.snapshot(), entry.model))
                }).await;
                if this.update_in(cx, |view, window, cx| {
                    view.restoring = false;
                    if let Some((snap, model)) = restored {
                        view.last_item_count = snap.items.len();
                        view.last_tail_len = transcript_tail_len(&snap.items);
                        view.render_snapshot = Some(snap);
                        if model.is_some() {
                            view.chat_model = model;
                        }
                        view.scroll_handle.scroll_to_bottom();
                    } else {
                        // Never resume an invisible backend session or overwrite its file.
                        view.history_session_id = format!("agent-{}-{}", view.pane_id, now_unix_ms());
                        view.last_session_id = None;
                        view.error_banner = Some("Could not restore this conversation. The saved history has not been changed.".into());
                        cx.emit(AgentViewEvent::StateChanged {
                            pane_id: view.pane_id, backend: view.backend, mode: view.mode,
                            effort: view.effort, session_id: None, running: false,
                        });
                    }
                    if view.focus_handle.is_focused(window) {
                        view.focus_composer(window, cx);
                    }
                    cx.notify();
                }).is_err() { return; }
                // load_history_snapshot_with_plan emitted a wake for the snapshot above.
                let _ = rx.try_recv();
            }
            while rx.recv().await.is_ok() {
                let updated = this.update_in(cx, |view, window, cx| {
                    let snap = runner_for_task.snapshot();
                    let now_running = matches!(snap.status, AgentRunStatus::Running);
                    view.sync_pi_ui_state(&snap, window, cx);
                    let item_count = snap.items.len();
                    let tail_len = transcript_tail_len(&snap.items);
                    let content_changed = item_count != view.last_item_count || tail_len != view.last_tail_len;
                    if content_changed {
                        view.last_item_count = item_count;
                        view.last_tail_len = tail_len;
                        if view.transcript_window.auto_follow {
                            view.scroll_handle.scroll_to_bottom();
                        }
                    }
                    if view.inspected_worker_id.as_deref().and_then(|id| snap.find_worker(id)).is_some() {
                        let scroll = &view.worker_scroll_handle;
                        if follows_worker_tail(f32::from(scroll.max_offset().y), f32::from(scroll.offset().y)) {
                            scroll.scroll_to_bottom();
                        }
                    }
                    let has_running_worker = snap
                        .subagents
                        .iter()
                        .any(|w| w.status == ToolCallStatus::Running);
                    // A live preview expansion shouldn't pin finished cards above the input.
                    if view.had_live_workers && !has_running_worker {
                        view.worker_dock_collapsed = None;
                        view.worker_history = false;
                    }
                    let workers_changed = view.had_live_workers != has_running_worker;
                    view.had_live_workers = has_running_worker;
                    if now_running || has_running_worker {
                        view.start_elapsed_tick_task(cx);
                    } else {
                        view._elapsed_tick_task = None;
                    }
                    let session_id = snap.session_id.clone().or_else(|| {
                        (!snap.items.is_empty()).then(|| view.history_session_id.clone())
                    });
                    let changed = session_id != view.last_session_id || now_running != view.was_running;
                    let queued = view.render_snapshot.as_ref().is_some_and(|s| s.pi_queued.len() != snap.pi_queued.len());
                    let finished = view.was_running && !now_running;
                    if finished {
                        view.refresh_checkpoint_summary(cx);
                    }
                    if changed || workers_changed || queued || (!now_running && content_changed)
                        || (now_running && now_unix_ms().saturating_sub(view.last_saved_ms) >= 5_000) {
                        view.queue_history(&snap);
                    }
                    if changed {
                        view.was_running = now_running;
                        view.last_session_id = session_id.clone();
                        cx.emit(AgentViewEvent::StateChanged {
                            pane_id: view.pane_id,
                            backend: view.backend,
                            mode: view.mode,
                            effort: view.effort,
                            session_id,
                            running: now_running,
                        });
                    }
                    if workers_changed && !changed {
                        cx.emit(AgentViewEvent::RefreshLiveChats);
                    }
                    view.find.refresh(&snap.items, cx);
                    view.render_snapshot = Some(snap);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
                // The bounded wake channel coalesces deltas between frames. Always take
                // the newest state rather than cloning long transcripts per token.
                cx.background_executor().timer(Duration::from_millis(16)).await;
            }
        });

        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            let next_surface = cx.global::<AppThemeState>().settings.agent_surface.clone().sanitized();
            if this.surface_config != next_surface {
                this.surface_config = next_surface;
            }
            cx.notify();
        });
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            this.close_all_popups(cx);
            cx.emit(AgentViewEvent::Focused(this.pane_id));
            if this.focus_handle.is_focused(window)
                && !this.has_open_modal()
                && !this.customize_drawer_open
                && let Some(req) = this.active_interactive_pi_ui_request()
                && matches!(
                    req.method,
                    PiExtensionUiMethod::Input | PiExtensionUiMethod::Editor
                )
            {
                let input_fh = this.pi_ui_input.read(cx).focus_handle(cx);
                window.defer(cx, move |window, cx| {
                    window.focus(&input_fh, cx);
                });
            }
            cx.notify();
        });
        let composer_sub =
            cx.subscribe_in(&composer_input, window, |this, _input, event, window, cx| {
                match event {
                    TextAreaEvent::Changed => {
                        this.completion_dismissed = false;
                        this.completion_selected_idx = 0;
                        cx.notify();
                    }
                    TextAreaEvent::Submit => {
                        let candidates = this.active_completions(cx);
                        if !candidates.is_empty() {
                            let idx = this
                                .completion_selected_idx
                                .min(candidates.len().saturating_sub(1));
                            if let Some(candidate) = candidates.get(idx).cloned() {
                                this.accept_completion(&candidate, true, window, cx);
                                return;
                            }
                        }
                        this.submit_composer(Some(window), cx);
                    }
                    TextAreaEvent::Cancel => {
                        if this.customize_drawer_open {
                            this.customize_drawer_open = false;
                            this.focus_composer(window, cx);
                            cx.notify();
                        } else if this.has_open_modal() {
                            this.close_all_modals(cx);
                            this.focus_composer(window, cx);
                        } else if !this.active_completions(cx).is_empty() {
                            this.completion_dismissed = true;
                            cx.notify();
                        } else if this.has_open_popup() {
                            this.close_all_popups(cx);
                            cx.notify();
                        } else if this.has_pending_interactive_pi_ui() {
                            this.cancel_active_pi_ui_request(Some(window), cx);
                        } else if this.is_running() {
                            this.stop_active_run(cx);
                        }
                    }
                    TextAreaEvent::PasteImage { bytes, mime_type } => {
                        this.attach_pasted_image(bytes.clone(), mime_type.clone(), cx);
                    }
                    TextAreaEvent::PasteFilePaths(paths) => {
                        this.attach_external_paths(paths.clone(), cx);
                    }
                }
            });

        let (history_picker, history_sub) = HistoryPicker::new(window, cx);
        let find_sub = cx.subscribe_in(&find_input, window, |this, _input, event, window, cx| {
            match event {
                TextInputEvent::Changed => {
                    this.find.active_match_idx = 0;
                    this.scroll_to_active_find_match(cx);
                    cx.notify();
                }
                TextInputEvent::Submit | TextInputEvent::MoveDown => {
                    this.step_transcript_find(1, cx);
                }
                TextInputEvent::MoveUp => {
                    this.step_transcript_find(-1, cx);
                }
                TextInputEvent::Cancel => {
                    this.close_transcript_find(window, cx);
                }
                TextInputEvent::Tab | TextInputEvent::ShiftTab => {}
            }
        });

        let pi_ui_input_sub =
            cx.subscribe_in(&pi_ui_input, window, |this, _input, event, window, cx| {
                match event {
                    TextAreaEvent::Changed => {
                        cx.notify();
                    }
                    TextAreaEvent::Submit => {
                        if let Some(req) = this.active_interactive_pi_ui_request() {
                            match req.method {
                                PiExtensionUiMethod::Input | PiExtensionUiMethod::Editor => {
                                    let val = this.pi_ui_input.read(cx).value().to_string();
                                    this.submit_pi_ui_response(
                                        req.id,
                                        Some(val),
                                        Some(window),
                                        cx,
                                    );
                                }
                                PiExtensionUiMethod::Select => {
                                    let (_, allows_custom) =
                                        split_select_custom_option(&req.options);
                                    if allows_custom {
                                        let val =
                                            this.pi_ui_input.read(cx).value().trim().to_string();
                                        if !val.is_empty() {
                                            this.submit_pi_ui_response(
                                                req.id,
                                                Some(val),
                                                Some(window),
                                                cx,
                                            );
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    TextAreaEvent::Cancel => {
                        this.cancel_active_pi_ui_request(Some(window), cx);
                    }
                    TextAreaEvent::PasteImage { .. } | TextAreaEvent::PasteFilePaths(_) => {}
                }
            });

        let model_picker_search_sub = cx.subscribe_in(
            &model_picker_search_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.pi_model_picker_selected = 0;
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    this.model_picker_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                }
                TextInputEvent::Submit
                | TextInputEvent::Tab
                | TextInputEvent::ShiftTab
                | TextInputEvent::MoveUp
                | TextInputEvent::MoveDown => {}
            },
        );

        let provider_picker_search_sub = cx.subscribe_in(
            &provider_picker_search_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.pi_provider_picker_selected = 0;
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    this.provider_picker_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                }
                TextInputEvent::Submit
                | TextInputEvent::Tab
                | TextInputEvent::ShiftTab
                | TextInputEvent::MoveUp
                | TextInputEvent::MoveDown => {}
            },
        );

        let git_branch = detect_git_context(&cwd).and_then(|g| g.branch);
        let (history_op_tx, history_op_rx) = smol::channel::unbounded::<HistoryOp>();
        let history_worker_task = cx.spawn(async move |this, cx| {
            while let Ok(op) = history_op_rx.recv().await {
                let dir = history_dir();
                let saved = match &op {
                    HistoryOp::Upsert(entry, ..) => Some(entry.updated_ms),
                    _ => None,
                };
                let updated_entries = cx
                    .background_executor()
                    .spawn(async move {
                        Ok(match op {
                            HistoryOp::Refresh => Some(list_session_history(&dir)),
                            HistoryOp::Upsert(entry, previous, refresh) => {
                                if let Err(err) = upsert_session_history(&dir, *entry) {
                                    tracing::warn!(
                                        "Failed to persist agent session history: {}",
                                        err
                                    );
                                    return Err(err.to_string());
                                }
                                if let Some(old) = previous {
                                    let _ = delete_session_history(&dir, &old);
                                }
                                refresh.then(|| list_session_history(&dir))
                            }
                            HistoryOp::TogglePin(session_id) => {
                                if let Err(err) = toggle_pin_session(&dir, &session_id) {
                                    tracing::warn!("Failed to toggle session pin: {}", err);
                                    return Err(err.to_string());
                                }
                                Some(list_session_history(&dir))
                            }
                            HistoryOp::Delete(session_id) => {
                                if let Err(err) = delete_session_history(&dir, &session_id) {
                                    tracing::warn!("Failed to delete session history: {}", err);
                                    return Err(err.to_string());
                                }
                                Some(list_session_history(&dir))
                            }
                        })
                    })
                    .await;
                if this.update(cx, |view, cx| {
                    match updated_entries {
                        Ok(entries) => {
                            if saved.is_some() && saved == view.pending_save {
                                view.pending_save = None;
                            }
                            if let Some(entries) = entries {
                                view.history_entries = entries;
                                view.history_picker.loaded = true;
                                view.filter_history(false, cx);
                                cx.notify();
                            }
                        }
                        Err(err) => {
                            view.error_banner = Some(format!("Could not update chat history: {err}"));
                            cx.notify();
                        }
                    }
                }).is_err()
                {
                    break;
                }
            }
        });

        let cwd_for_index = cwd.clone();
        let files_index_task = cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { index_project_files(&cwd_for_index, 1000) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.workspace_files = files;
                cx.notify();
            });
        });

        let cwd_for_cfg = cwd.clone();
        let config_discovery_task = cx.spawn(async move |this, cx| {
            let discovery = cx
                .background_executor()
                .spawn(async move { discover_agent_configs(&cwd_for_cfg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.config_discovery = discovery;
                view.config_loading = false;
                cx.notify();
            });
        });

        let cwd_for_pi = cwd.clone();
        let pi_resources_task = cx.spawn(async move |this, cx| {
            let resources = cx
                .background_executor()
                .spawn(async move { discover_pi_resources(&cwd_for_pi) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.pi_resources = resources;
                view.pi_resources_loading = false;
                cx.notify();
            });
        });

        let (initial_agent_cfg, initial_surface_cfg) = cx
            .try_global::<AppThemeState>()
            .map(|state| {
                (
                    state.settings.agent_config.clone(),
                    state.settings.agent_surface.clone().sanitized(),
                )
            })
            .unwrap_or_default();

        let (stock_pi, models_loading, models_task) = if backend.is_pi_family() {
            let pi_bin_for_models =
                resolve_agent_binary_with_config(backend, &initial_agent_cfg);
            let catalog_cwd = cwd.clone();
            let initial_sync_cfg = initial_agent_cfg.clone();
            let is_omp_for_models = pi_bin_for_models
                .as_deref()
                .is_some_and(term_core::is_omp_binary);
            let stock_pi = pi_bin_for_models.is_some() && !is_omp_for_models;
            let task = cx.spawn(async move |this, cx| {
                let catalog = cx
                    .background_executor()
                    .spawn(async move {
                        let catalog = term_core::pi_runtime::discover_pi_pane_catalog(
                            pi_bin_for_models.as_deref(),
                            &catalog_cwd,
                            &initial_sync_cfg.pi,
                        );
                        if catalog.live_discovered
                            && initial_sync_cfg.pi.sync_to_pi_json
                            && !is_omp_for_models
                        {
                            let _ = term_core::sync_runtime_settings_to_disk_with_config(
                                &initial_sync_cfg.pi,
                                &initial_sync_cfg,
                            );
                        }
                        catalog
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.apply_discovered_model_catalog(catalog, cx);
                });
            });
            (stock_pi, true, Some(task))
        } else {
            (false, false, None)
        };

        let mode = if initial_agent_cfg.pi.tasks.start_in_plan_mode && matches!(mode, AgentMode::Auto)
        {
            AgentMode::Plan
        } else {
            mode
        };

        Self {
            pane_id,
            cwd,
            backend,
            mode,
            effort,
            protocol_override: None,
            git_branch,
            detected: detect_available_backends_with_config(&initial_agent_cfg),
            runner,
            app_bridge: None,
            last_checkpoint: None,
            checkpoint_summary: None,
            checkpoint_notice: None,
            error_banner: None,
            composer_input,
            pending_attachments: Vec::new(),
            header_runtime_popup: Popup::default(),
            composer_mode_popup: Popup::default(),
            composer_todo_popup: Popup::default(),
            context_modal_open: false,
            usage_modal_open: false,
            usage_details_tab: false,
            usage_updated_ms: now_unix_ms(),
            model_picker_open: false,
            model_picker_provider_filter: None,
            model_picker_was_open_on_down: false,
            model_picker_search_input,
            pi_model_picker_selected: 0,
            customize_drawer_open: false,
            surface_config: initial_surface_cfg,
            provider_picker_open: false,
            provider_picker_search_input,
            pi_provider_picker_selected: 0,
            stock_pi,
            available_models: fallback_pi_available_models(),
            models_loading,
            models_live_discovered: false,
            chat_model: initial_chat_model(&initial_agent_cfg),
            discovered_active_thinking: None,
            model_override_active: false,
            thinking_override_active: false,
            pane_width_px: Rc::new(Cell::new(0.0)),
            pane_height_px: Rc::new(Cell::new(0.0)),
            history_open: false,
            history_entries: Vec::new(),
            live_history: Vec::new(),
            history_picker,
            history_session_id,
            restoring: initial_session_id.is_some(),
            last_saved_ms: 0,
            pending_save: None,
            last_session_id: initial_session_id.clone(),
            render_snapshot: None,
            history_op_tx,
            find: TranscriptFindState {
                open: false,
                input: find_input,
                active_match_idx: 0,
                matches: Vec::new(),
                match_ids: HashSet::new(),
            },
            recap_open: false,
            recap_copied: false,
            config_drawer_open: false,
            config_drawer_scroll: ScrollHandle::new(),
            config_discovery: AgentConfigDiscovery::default(),
            config_loading: true,
            skill_commands: Vec::new(),
            pi_resources: PiResourceDiscovery::default(),
            pi_resources_loading: true,
            pi_ui_input,
            pi_ui_active_request_id: None,
            pi_ui_select_index: 0,
            dismissed_pi_ui_ids: HashSet::new(),
            dismissed_compaction_sig: None,
            worker_item_toggles: HashSet::new(),
            expanded_fold_groups: HashSet::new(),
            all_tools_expanded: false,
            pending_handoff: None,
            workspace_files: Vec::new(),
            completion_selected_idx: 0,
            completion_dismissed: false,
            copied_item_key: None,
            artifact_cache: HashMap::new(),
            artifact_source_view: HashSet::new(),
            inspected_worker_id: None,
            worker_scroll_handle: ScrollHandle::new(),
            worker_dock_collapsed: None,
            had_live_workers: false,
            worker_history: false,
            worker_bento_scroll_handle: ScrollHandle::new(),
            worker_dock_scroll_handle: ScrollHandle::new(),
            scroll_handle,
            transcript_window: TranscriptWindow::latest(),
            rendered_item_child_indices: Rc::new(RefCell::new(HashMap::new())),
            focus_handle,
            last_item_count: 0,
            last_tail_len: 0,
            was_running: false,
            _wakeup_task: wakeup_task,
            _elapsed_tick_task: None,
            _checkpoint_task: None,
            launch: RefCell::new(None),
            _files_index_task: Some(files_index_task),
            _config_discovery_task: Some(config_discovery_task),
            _pi_resources_task: Some(pi_resources_task),
            _models_task: models_task,
            _copy_feedback_task: None,
            _export_task: None,
            _recap_copy_task: None,
            _history_worker_task: history_worker_task,
            _subscriptions: vec![
                theme_sub,
                focus_in_sub,
                composer_sub,
                history_sub,
                find_sub,
                pi_ui_input_sub,
                model_picker_search_sub,
                provider_picker_search_sub,
            ],
        }
    }

    fn sync_runner_extra_env(&self) {
        let mut env = vec![(
            "TERMEMU_AGENT_PANE_ID".to_string(),
            self.pane_id.0.to_string(),
        )];
        if let Some(ref bridge) = self.app_bridge {
            env.extend(bridge.env_vars());
        }
        self.runner.set_extra_env(env);
    }

    pub fn set_app_bridge(&mut self, bridge: Arc<TermEmuAppBridge>) {
        self.app_bridge = Some(bridge);
        self.sync_runner_extra_env();
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring {
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.history_open {
            self.history_picker.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        self.composer_input
            .update(cx, |input, cx| input.focus(window, cx));
    }

    fn focus_active_input_or_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(req) = self.active_interactive_pi_ui_request()
            && matches!(
                req.method,
                PiExtensionUiMethod::Input | PiExtensionUiMethod::Editor
            )
        {
            self.pi_ui_input
                .update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        self.focus_composer(window, cx);
    }

    fn has_active_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus_handle.is_focused(window)
            || self.composer_input.read(cx).focus_handle(cx).is_focused(window)
            || self.pi_ui_input.read(cx).focus_handle(cx).is_focused(window)
            || self.find.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn display_title(&self) -> SharedString {
        SharedString::from(fun_agent_session_name(self.pane_id.0.as_u64_pair().0))
    }

    pub fn stop(&self) {
        self.launch.take();
        self.runner.stop();
    }

    pub fn is_running(&self) -> bool {
        self.launch.borrow().is_some() || self.runner.is_running()
    }

    pub fn active_session_id(&self) -> Option<String> {
        self.runner.session_id().or_else(|| self.last_session_id.clone())
    }

    pub(crate) fn owns_chat(&self, id: &str) -> bool {
        self.history_session_id == id || self.active_session_id().as_deref() == Some(id)
    }

    pub fn send_initial_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        self.send_prompt_text(prompt, cx);
    }

    pub fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring { return; }
        if self.history_open {
            self.history_picker.input.update(cx, |input, cx| {
                input.select_all_text(cx);
                input.focus(window, cx);
            });
            return;
        }
        self.find.open = true;
        self.find.input.update(cx, |input, cx| {
            input.select_all_text(cx);
            input.focus(window, cx);
        });
        self.scroll_to_active_find_match(cx);
        cx.notify();
    }

    pub fn toggle_transcript_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.open && self.find.input.read(cx).focus_handle(cx).is_focused(window) {
            self.close_transcript_find(window, cx);
            return;
        }
        self.open_find_bar(window, cx);
    }

    fn has_open_popup(&self) -> bool {
        self.header_runtime_popup.is_open()
            || self.composer_mode_popup.is_open()
            || self.composer_todo_popup.is_open()
    }

    fn close_all_popups(&mut self, cx: &mut Context<Self>) {
        if self.header_runtime_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.header_runtime_popup);
        }
        if self.composer_mode_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.composer_mode_popup);
        }
        if self.composer_todo_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.composer_todo_popup);
        }
    }

    fn is_pi_family(&self) -> bool {
        is_pi_family_backend(self.backend)
    }

    fn pane_key(&self) -> u64 {
        self.pane_id.0.as_u64_pair().0
    }

    fn effective_provider(&self) -> &str {
        self.chat_model.as_ref().map_or("", |(provider, _)| provider.trim())
    }

    fn effective_thinking_level(&self, cfg: &AgentHarnessSettings) -> PiThinkingLevel {
        if !self.thinking_override_active
            && cfg.pi.default_thinking_level == PiThinkingLevel::default()
            && let Some(discovered) = self.discovered_active_thinking
        {
            return discovered;
        }
        cfg.pi.default_thinking_level
    }

    fn has_open_modal(&self) -> bool {
        self.history_open
            || self.context_modal_open
            || self.usage_modal_open
            || self.model_picker_open
            || self.provider_picker_open
    }

    fn close_all_modals(&mut self, cx: &mut Context<Self>) {
        let changed = self.has_open_modal() || self.customize_drawer_open;
        self.history_open = false;
        self.customize_drawer_open = false;
        self.context_modal_open = false;
        self.usage_modal_open = false;
        self.model_picker_open = false;
        self.provider_picker_open = false;
        if changed {
            cx.notify();
        }
    }

    fn toggle_customize_drawer(&mut self, cx: &mut Context<Self>) {
        if self.customize_drawer_open {
            self.customize_drawer_open = false;
        } else {
            self.close_all_popups(cx);
            self.context_modal_open = false;
            self.usage_modal_open = false;
            self.model_picker_open = false;
            self.provider_picker_open = false;
            self.config_drawer_open = false;
            self.history_open = false;
            self.customize_drawer_open = true;
        }
        cx.notify();
    }

    fn open_settings(&mut self, category: PiSettingsCategory, cx: &mut Context<Self>) {
        self.close_all_popups(cx);
        self.close_all_modals(cx);
        cx.emit(AgentViewEvent::OpenSettings(category));
    }

    fn open_context_modal(&mut self, cx: &mut Context<Self>) {
        self.close_all_popups(cx);
        self.customize_drawer_open = false;
        self.usage_modal_open = false;
        self.model_picker_open = false;
        self.provider_picker_open = false;
        self.context_modal_open = true;
        cx.notify();
    }

    fn open_usage_modal(&mut self, cx: &mut Context<Self>) {
        self.close_all_popups(cx);
        self.customize_drawer_open = false;
        self.context_modal_open = false;
        self.model_picker_open = false;
        self.provider_picker_open = false;
        self.usage_modal_open = true;
        self.usage_updated_ms = now_unix_ms();
        self.refresh_history_entries();
        cx.notify();
    }

    fn apply_discovered_model_catalog(
        &mut self,
        catalog: term_core::PiLiveModelCatalog,
        cx: &mut Context<Self>,
    ) {
        if !catalog.models.is_empty() {
            self.available_models = catalog.models;
        }
        self.skill_commands = catalog.skill_commands;
        self.models_live_discovered = catalog.live_discovered;
        self.models_loading = false;
        // Discovery runs in a separate CLI session. Its defaults can seed an automatic
        // chat once, but must never replace a restored choice or a pick made mid-refresh.
        if self.chat_model.is_none() {
            if !self.thinking_override_active && let Some(level) = catalog.active_thinking {
                self.discovered_active_thinking = Some(level);
                if self.agent_config(cx).pi.default_thinking_level == PiThinkingLevel::default() {
                    self.effort = effort_for_pi_thinking(level);
                }
            }
            self.chat_model = catalog.active_provider.zip(catalog.active_model_id)
                .filter(|(provider, model)| !provider.trim().is_empty() && !model.trim().is_empty());
        }
        // Clear stale provider filter if the refreshed list no longer includes it
        if let Some(cur_prov) = self.model_picker_provider_filter.as_deref()
            && !self
                .available_models
                .iter()
                .any(|m| m.provider.eq_ignore_ascii_case(cur_prov))
        {
            self.model_picker_provider_filter = None;
        }
        cx.notify();
    }

    pub fn refresh_available_models(&mut self, cx: &mut Context<Self>) {
        if !self.is_pi_family() {
            self.stock_pi = false;
            self.models_loading = false;
            cx.notify();
            return;
        }
        let cfg = self.agent_config(cx);
        let bin = resolve_agent_binary_with_config(self.backend, &cfg);
        let cwd = self.cwd.clone();
        let is_omp_bin = bin.as_deref().is_some_and(term_core::is_omp_binary);
        self.stock_pi = bin.is_some() && !is_omp_bin;
        self.models_loading = true;
        cx.notify();
        self._models_task = Some(cx.spawn(async move |this, cx| {
            let catalog = cx
                .background_executor()
                .spawn(async move {
                    let catalog =
                        term_core::pi_runtime::discover_pi_pane_catalog(bin.as_deref(), &cwd, &cfg.pi);
                    if catalog.live_discovered && cfg.pi.sync_to_pi_json && !is_omp_bin {
                        let _ = term_core::sync_runtime_settings_to_disk_with_config(&cfg.pi, &cfg);
                    }
                    catalog
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.apply_discovered_model_catalog(catalog, cx);
            });
        }));
    }

    fn apply_selected_model(
        &mut self,
        provider_id: String,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        self.model_override_active = true;
        if self.is_pi_family() && self.runner.is_running() {
            match self.runner.send_pi_set_model(&provider_id, &model_id) {
                Ok(()) => self.model_override_active = false,
                Err(err) => {
                    self.checkpoint_notice = Some((
                        NoticeTone::Warning,
                        format!("Saved model for next turn ({err})"),
                    ));
                }
            }
        }
        self.chat_model = Some((provider_id, model_id));
        self.save_chat_choice(cx);
        cx.notify();
    }

    fn toggle_model_picker(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.model_picker_open {
            self.model_picker_open = false;
            if let Some(w) = window {
                self.focus_composer(w, cx);
            }
        } else {
            self.close_all_popups(cx);
            self.customize_drawer_open = false;
            self.context_modal_open = false;
            self.usage_modal_open = false;
            self.provider_picker_open = false;
            self.model_picker_open = true;
            self.pi_model_picker_selected = 0;
            // Refresh live available models from pi/omp each time the picker opens
            self.refresh_available_models(cx);
            if let Some(w) = window {
                self.model_picker_search_input
                    .update(cx, |input, cx| input.focus(w, cx));
            }
        }
        cx.notify();
    }

    fn toggle_provider_picker(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.provider_picker_open {
            self.provider_picker_open = false;
            if let Some(w) = window {
                self.focus_composer(w, cx);
            }
        } else {
            self.close_all_popups(cx);
            self.customize_drawer_open = false;
            self.context_modal_open = false;
            self.usage_modal_open = false;
            self.model_picker_open = false;
            self.provider_picker_open = true;
            self.pi_provider_picker_selected = 0;
            self.refresh_available_models(cx);
            if let Some(w) = window {
                self.provider_picker_search_input
                    .update(cx, |input, cx| input.focus(w, cx));
            }
        }
        cx.notify();
    }

    fn select_provider_with_model(
        &mut self,
        provider_id: String,
        preferred_model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let display = pi_provider_display_name(&provider_id);
        let current = self.chat_model.as_ref().map(|(_, id)| id.as_str());
        let mut models = self.available_models.iter().filter(|m| {
            m.provider.eq_ignore_ascii_case(&provider_id) && !m.id.trim().is_empty()
        });
        let next_model = models.clone()
            .find(|m| current.is_some_and(|id| m.id.eq_ignore_ascii_case(id)))
            .map(|m| m.id.clone())
            .or_else(|| preferred_model.filter(|id| !id.trim().is_empty()))
            .or_else(|| models.next().map(|m| m.id.clone()));
        let Some(model) = next_model else {
            // Neither the live RPC nor a new CLI launch can select a provider alone.
            self.checkpoint_notice = Some((
                NoticeTone::Warning,
                format!("No models available for {display}. Sign in or refresh the model list."),
            ));
            cx.notify();
            return;
        };
        self.model_picker_provider_filter = Some(provider_id.clone());
        self.pi_model_picker_selected = 0;
        self.checkpoint_notice = Some((
            NoticeTone::Success,
            format!("Switched provider to {display} ({model})"),
        ));
        self.apply_selected_model(provider_id, model, cx);
    }

    fn start_elapsed_tick_task(&mut self, cx: &mut Context<Self>) {
        if self._elapsed_tick_task.is_some() {
            return;
        }
        let runner_for_tick = Arc::clone(&self.runner);
        self._elapsed_tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if runner_for_tick.is_running() || runner_for_tick.has_running_workers() {
                    if this.update(cx, |_view, cx| cx.notify()).is_err() {
                        break;
                    }
                } else {
                    let _ = this.update(cx, |view, _cx| {
                        view._elapsed_tick_task = None;
                    });
                    break;
                }
            }
        }));
    }

    fn stop_active_run(&mut self, cx: &mut Context<Self>) {
        self._elapsed_tick_task = None;
        self.stop();
        cx.notify();
    }

    pub(crate) fn history_visible(&self) -> bool {
        self.history_open
    }

    pub(crate) fn set_live_history(&mut self, rows: Vec<SessionHistoryEntry>, cx: &mut Context<Self>) {
        if self.live_history.iter().any(|old| !rows.iter().any(|r| r.id == old.id)) {
            self.refresh_history_entries();
        }
        self.live_history = rows;
        self.filter_history(false, cx);
        cx.notify();
    }

    pub(crate) fn live_history_row(&self) -> Option<SessionHistoryEntry> {
        if !self.is_running() && !self.runner.has_running_workers() {
            return None;
        }
        let snapshot = self.render_snapshot.as_ref();
        let title = snapshot.filter(|s| !s.items.is_empty()).map(|s| auto_title_from_items(&s.items))
            .or_else(|| self.launch.borrow().as_ref().map(|l| truncate_preview_chars(&l.prompt, 70)))
            .unwrap_or_else(|| self.display_title().to_string());
        Some(SessionHistoryEntry {
            id: self.active_session_id().unwrap_or_else(|| self.history_session_id.clone()),
            title,
            backend: self.backend,
            model: self.chat_model.clone(),
            cwd: self.cwd.clone(),
            turn_count: snapshot.map_or(0, |s| s.total_turns),
            total_cost_usd: None,
            pinned: false,
            archived: false,
            updated_ms: self.last_saved_ms,
            preview: String::new(),
            items: Vec::new(),
            plan_steps: Vec::new(),
        })
    }

    fn refresh_history_entries(&self) {
        let _ = self.history_op_tx.try_send(HistoryOp::Refresh);
    }

    fn history_snapshot(&self, snap: &AgentTranscriptState) -> Option<SessionHistoryEntry> {
        let id = snap.session_id.clone().filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.history_session_id.clone());
        let mut items = snap.items.clone();
        let launch = self.launch.borrow();
        if let Some(pending) = launch.as_ref() {
            for (text, attachments) in std::iter::once((&pending.prompt, &pending.attachments))
                .chain(pending.inputs.iter().map(|input| (&input.text, &input.attachments)))
            {
                items.push(TranscriptItem::UserPrompt {
                    id: Uuid::new_v4(), text: text.clone(), timestamp_ms: now_unix_ms(),
                    attachments: attachments.clone(),
                });
            }
        }
        for queued in &snap.pi_queued {
            items.push(TranscriptItem::UserPrompt {
                id: queued.id, text: queued.text.clone(), timestamp_ms: now_unix_ms(),
                attachments: queued.attachments.clone(),
            });
        }
        if items.is_empty() {
            return None;
        }
        if launch.is_some() || matches!(snap.status, AgentRunStatus::Running) || !snap.pi_queued.is_empty() {
            items.push(TranscriptItem::SystemNotice {
                id: Uuid::new_v4(),
                text: "Interrupted before completion. Queued messages may not have been delivered. Review before resending.".into(),
                is_error: false,
                is_info: true,
            });
        }
        Some(SessionHistoryEntry {
            title: auto_title_from_items(&items),
            backend: self.backend,
            model: self.chat_model.clone(),
            cwd: self.cwd.clone(),
            turn_count: snap.total_turns,
            total_cost_usd: snap.total_cost_usd,
            pinned: self.history_entries.iter().any(|e| e.id == id && e.pinned),
            archived: false,
            updated_ms: now_unix_ms(),
            preview: extract_session_preview(&items),
            items,
            id,
            plan_steps: snap.plan_steps.clone(),
        })
    }

    fn queue_history(&mut self, snap: &AgentTranscriptState) {
        if let Some(entry) = self.history_snapshot(snap) {
            self.last_saved_ms = entry.updated_ms;
            self.pending_save = Some(entry.updated_ms);
            let previous = self.provisional_id(&entry.id);
            let _ = self.history_op_tx.try_send(HistoryOp::Upsert(Box::new(entry), previous, self.history_open));
        }
    }

    // During startup we may only have a local history key. Never pass that key to the CLI.
    fn provisional_id(&self, id: &str) -> Option<String> {
        (id != self.history_session_id && self.history_session_id.starts_with("agent-")
            && self.last_session_id.as_deref() == Some(self.history_session_id.as_str()))
            .then(|| self.history_session_id.clone())
    }

    pub(crate) fn flush_history(&self) -> Option<String> {
        if self.restoring { return self.last_session_id.clone(); }
        if self.pending_save.is_none() && !self.is_running() && !self.runner.has_running_workers()
            && !self.was_running && self.last_item_count > 0 && self.render_snapshot.is_some() {
            return self.last_session_id.clone();
        }
        let entry = self.history_snapshot(&self.runner.snapshot())?;
        let id = entry.id.clone();
        let dir = history_dir();
        if let Err(err) = upsert_session_history(&dir, entry) {
            tracing::warn!("Could not save chat: {err}");
            return self.last_session_id.clone();
        }
        if let Some(old) = self.provisional_id(&id) {
            let _ = delete_session_history(&dir, &old);
        }
        Some(id)
    }

    fn save_chat_choice(&mut self, _cx: &mut Context<Self>) {
        self.queue_history(&self.runner.snapshot());
    }

    fn open_chat(&mut self, target: Option<(String, PathBuf, AgentBackend)>, cx: &mut Context<Self>) {
        let (session_id, cwd, backend) = match target {
            Some((id, cwd, backend)) => (Some(id), cwd, backend),
            None => (None, self.cwd.clone(), self.backend),
        };
        // The original entity keeps its runner, launch task, draft, scroll position and queue.
        cx.emit(AgentViewEvent::OpenChat { cwd, backend, mode: self.mode, effort: self.effort, session_id });
    }

    fn toggle_pin_history_entry(&mut self, session_id: String, _cx: &mut Context<Self>) {
        let _ = self.history_op_tx.try_send(HistoryOp::TogglePin(session_id));
    }

    fn delete_history_entry(&mut self, session_id: String, _cx: &mut Context<Self>) {
        let _ = self.history_op_tx.try_send(HistoryOp::Delete(session_id));
    }

    fn refresh_checkpoint_summary(&mut self, cx: &mut Context<Self>) {
        let Some(cp) = self.last_checkpoint.clone() else {
            return;
        };
        let cwd = self.cwd.clone();
        self._checkpoint_task = Some(cx.spawn(async move |this, cx| {
            let summary = cx
                .background_executor()
                .spawn(async move { summarize_since_checkpoint(&cwd, &cp) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if summary.changed_files > 0 {
                    view.checkpoint_summary = Some(summary);
                } else {
                    view.checkpoint_summary = None;
                }
                cx.notify();
            });
        }));
    }

    fn undo_last_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(cp) = self.last_checkpoint.take() else {
            return;
        };
        let cwd = self.cwd.clone();
        self.checkpoint_summary = None;
        self._checkpoint_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { restore_turn_checkpoint(&cwd, &cp) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.checkpoint_notice = Some(match res {
                    Ok(()) => (
                        NoticeTone::Success,
                        "Reverted workspace edits to pre-turn checkpoint.".to_string(),
                    ),
                    Err(err) => (NoticeTone::Danger, err.to_string()),
                });
                cx.notify();
            });
        }));
    }

    fn keep_last_checkpoint(&mut self, cx: &mut Context<Self>) {
        self.last_checkpoint = None;
        self.checkpoint_summary = None;
        cx.notify();
    }

    fn copy_transcript_text(&mut self, item_key: u64, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_item_key = Some(item_key);
        self._copy_feedback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_item_key == Some(item_key) {
                    view.copied_item_key = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn handle_transcript_scroll_wheel(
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
        let max_scroll_y = f32::from(self.scroll_handle.max_offset().y);
        let scroll_top = -f32::from(self.scroll_handle.offset().y);
        if delta_y_px > 0.0 {
            if max_scroll_y > 4.0 && self.transcript_window.auto_follow {
                self.transcript_window.auto_follow = false;
                cx.notify();
            }
        } else if !self.transcript_window.auto_follow
            && scroll_top - delta_y_px >= max_scroll_y - 28.0
        {
            self.jump_to_latest();
            cx.notify();
        }
    }

    fn jump_to_latest(&mut self) {
        self.transcript_window.follow_latest();
        self.rendered_item_child_indices.borrow_mut().clear();
        self.scroll_handle.scroll_to_bottom();
    }

    fn sync_composer_placeholder_for_worker(&mut self, cx: &mut Context<Self>) {
        let placeholder = if self.pi_ui_active_request_id.is_some() {
            "Answer the prompt above (or type here to steer)…".to_string()
        } else if let Some(ref wid) = self.inspected_worker_id {
            let snap = self.runner.snapshot();
            let name = snap
                .find_worker(wid)
                .map(|w| w.display_name().to_string())
                .unwrap_or_else(|| wid.clone());
            if self.runner.is_running() {
                format!("Steer {name} via Emu… (Enter injects mid-run)")
            } else {
                format!("Message Emu about {name}…")
            }
        } else {
            composer_placeholder_for_backend(self.backend)
        };
        self.composer_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
        });
    }

    /// Returns the inspected worker id when it is a still-running Emu subagent (not a shell
    /// background job), so the composer can use omp's native `steer_subagent` RPC command.
    fn inspected_subagent_id_for_native_steer(&self) -> Option<String> {
        let wid = self.inspected_worker_id.as_ref()?;
        let snap = self.runner.snapshot();
        snap.find_worker(wid)
            .filter(|w| {
                w.kind == AgentWorkerKind::Subagent && w.status == ToolCallStatus::Running
            })
            .map(|w| w.id.clone())
    }

    fn scope_prompt_to_inspected_worker(&self, raw: &str) -> String {
        if is_builtin_slash_command(raw.trim()) {
            return raw.to_string();
        }
        let Some(ref wid) = self.inspected_worker_id else {
            return raw.to_string();
        };
        let snap = self.runner.snapshot();
        let resolved_id = snap.resolve_worker_id(wid).to_string();
        let name = snap
            .find_worker(wid)
            .map(|w| w.display_name().to_string())
            .unwrap_or_else(|| resolved_id.clone());
        format!("[Regarding subagent \"{name}\" ({resolved_id})]: {}", raw.trim())
    }

    fn toggle_inspect_worker(&mut self, worker_id: String, cx: &mut Context<Self>) {
        let snap = self.runner.snapshot();
        let target_id = snap.resolve_worker_id(&worker_id).to_string();
        let current_resolved = self
            .inspected_worker_id
            .as_deref()
            .map(|id| snap.resolve_worker_id(id));
        if current_resolved == Some(target_id.as_str()) {
            self.inspected_worker_id = None;
        } else {
            self.inspected_worker_id = Some(target_id);
            if snap.find_worker(&worker_id).is_some_and(|w| w.status == ToolCallStatus::Running) {
                self.worker_scroll_handle.scroll_to_bottom();
            } else {
                self.worker_scroll_handle.set_offset(point(px(0.0), px(0.0)));
            }
        }
        self.sync_composer_placeholder_for_worker(cx);
        cx.notify();
    }

    fn return_to_main_thread(&mut self, cx: &mut Context<Self>) {
        if self.inspected_worker_id.take().is_some() {
            self.sync_composer_placeholder_for_worker(cx);
            cx.notify();
        }
    }

    fn active_completions(&self, cx: &Context<Self>) -> Vec<CompletionCandidate> {
        if self.has_open_popup() || self.completion_dismissed {
            return Vec::new();
        }
        let text = self.composer_input.read(cx).value();
        let mut candidates = compute_completion_candidates(text, &self.workspace_files);
        if self.is_pi_family() && text.trim_start().starts_with('/') {
            let cfg = self.agent_config(cx);
            if self.stock_pi && self.inspected_worker_id.is_none() {
                add_runtime_commands(text, &cfg, self.mode, self.is_running(), &mut candidates);
            }
            if cfg.pi.tasks.skill_commands {
                add_skill_completions(text, &self.skill_commands, &mut candidates);
            }
        }
        candidates
    }

    fn accept_completion(
        &mut self,
        candidate: &CompletionCandidate,
        from_enter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.completion_selected_idx = 0;
        self.completion_dismissed = true;
        if from_enter && candidate.run_on_enter {
            let cmd = candidate.insert_value.clone();
            self.composer_input.update(cx, |input, cx| {
                input.clear(cx);
                input.focus(window, cx);
            });
            self.execute_prompt_or_command(cmd, Some(window), cx);
            return;
        }
        let val = candidate.insert_value.clone();
        self.composer_input.update(cx, |input, cx| {
            input.set_value(val, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn handle_composer_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.key == "enter"
            && keystroke.modifiers.alt
            && !keystroke.modifiers.platform
            && !keystroke.modifiers.control
            && !keystroke.modifiers.shift
            && self.is_pi_family()
            && self.is_running()
        {
            self.submit_pi_follow_up(Some(window), cx);
            cx.stop_propagation();
            return;
        }

        let candidates = self.active_completions(cx);
        if candidates.is_empty() {
            return;
        }
        let has_cmd_mod = keystroke.modifiers.platform || keystroke.modifiers.control;
        if has_cmd_mod {
            return;
        }

        let len = candidates.len();
        match keystroke.key.as_str() {
            "up" if !keystroke.modifiers.shift && !keystroke.modifiers.alt => {
                self.completion_selected_idx = if self.completion_selected_idx == 0 {
                    len.saturating_sub(1)
                } else {
                    self.completion_selected_idx - 1
                };
                cx.stop_propagation();
                cx.notify();
            }
            "down" if !keystroke.modifiers.shift && !keystroke.modifiers.alt => {
                self.completion_selected_idx = (self.completion_selected_idx + 1) % len;
                cx.stop_propagation();
                cx.notify();
            }
            "tab" if !keystroke.modifiers.shift && !keystroke.modifiers.alt => {
                let idx = self.completion_selected_idx.min(len.saturating_sub(1));
                if let Some(candidate) = candidates.get(idx).cloned() {
                    self.accept_completion(&candidate, false, window, cx);
                }
                cx.stop_propagation();
            }
            "enter" if !keystroke.modifiers.shift && !keystroke.modifiers.alt => {
                let idx = self.completion_selected_idx.min(len.saturating_sub(1));
                if let Some(candidate) = candidates.get(idx).cloned() {
                    self.accept_completion(&candidate, true, window, cx);
                }
                cx.stop_propagation();
            }
            "escape" => {
                self.completion_dismissed = true;
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    fn attach_pasted_image(
        &mut self,
        bytes: Vec<u8>,
        mime_type: String,
        cx: &mut Context<Self>,
    ) {
        if self.pending_attachments.len() >= MAX_PENDING_IMAGE_ATTACHMENTS {
            self.checkpoint_notice = Some((NoticeTone::Warning, image_limit_message(1)));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { save_pasted_screenshot_bytes(&bytes, &mime_type) })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(att) => {
                    if let Some(notice) =
                        merge_image_attachments(&mut view.pending_attachments, [att], &[])
                    {
                        view.checkpoint_notice = Some(notice);
                    }
                    cx.notify();
                }
                Err(err) => {
                    view.checkpoint_notice = Some((
                        NoticeTone::Danger,
                        format!("Failed to attach screenshot: {err}"),
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn attach_external_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let mut image_paths = Vec::new();
        let mut other_paths = Vec::new();
        for path in paths {
            if is_supported_image_path(&path) {
                image_paths.push(path);
            } else {
                other_paths.push(path);
            }
        }

        if !other_paths.is_empty() {
            let cwd = self.cwd.clone();
            let mut mentions = String::new();
            for path in &other_paths {
                let display = path
                    .strip_prefix(&cwd)
                    .unwrap_or(path.as_path())
                    .display()
                    .to_string();
                if !display.is_empty() {
                    if !mentions.is_empty() {
                        mentions.push(' ');
                    }
                    mentions.push('@');
                    mentions.push_str(&display);
                }
            }
            if !mentions.is_empty() {
                self.composer_input.update(cx, |input, cx| {
                    let existing = input.value();
                    let needs_leading_space = !existing.is_empty()
                        && !existing.chars().next_back().is_some_and(char::is_whitespace);
                    let to_insert = if needs_leading_space {
                        format!(" {mentions} ")
                    } else {
                        format!("{mentions} ")
                    };
                    input.insert_text(&to_insert, cx);
                });
            }
        }

        if image_paths.is_empty() {
            return;
        }

        cx.spawn(async move |this, cx| {
            let (prepared, errors) = cx
                .background_executor()
                .spawn(async move {
                    let mut prepared = Vec::new();
                    let mut errors = Vec::new();
                    for path in image_paths {
                        match prepare_image_attachment_from_path(&path) {
                            Ok(att) => prepared.push(att),
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                    (prepared, errors)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if let Some(notice) =
                    merge_image_attachments(&mut view.pending_attachments, prepared, &errors)
                {
                    view.checkpoint_notice = Some(notice);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_pending_attachment(&mut self, path: &Path, cx: &mut Context<Self>) {
        let before = self.pending_attachments.len();
        self.pending_attachments.retain(|att| att.path != path);
        if self.pending_attachments.len() != before {
            cx.notify();
        }
    }

    fn open_image_attachment_picker(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach screenshots or images".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && !paths.is_empty()
            {
                let _ = this.update(cx, |view, cx| {
                    view.attach_external_paths(paths, cx);
                });
            }
        })
        .detach();
    }

    fn open_attachment_in_preview(&self, path: PathBuf, cx: &mut Context<Self>) {
        cx.background_executor()
            .spawn(async move {
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(&path).status();
                #[cfg(not(target_os = "macos"))]
                let _ = std::process::Command::new("xdg-open").arg(&path).status();
            })
            .detach();
    }

    fn runtime_command_blocked(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        let Some(command @ ("/ask" | "/build" | "/goal")) = prompt.split_whitespace().next() else {
            return false;
        };
        if !self.stock_pi {
            return false;
        }
        let cfg = self.agent_config(cx);
        let extension = if command == "/ask" { "emu-btw" } else { "emu-goal" };
        let reason = if !term_core::is_emu_extension_enabled(extension, &cfg.emu_extensions_disabled) {
            "Enable the command’s extension in Emu settings first."
        } else if self.inspected_worker_id.is_some() {
            "Return to the main chat to use this command."
        } else if command != "/ask" && !cfg.pi.tasks.goal_mode {
            "Enable Goal Mode in Emu settings first."
        } else if command == "/build" && self.mode == AgentMode::Plan {
            "Leave Plan mode before starting a build."
        } else if command == "/build" && self.is_running() {
            "Finish or stop the current run before starting a new build."
        } else if command != "/build" && !self.pending_attachments.is_empty() {
            "Remove attachments before sending a side question or goal command."
        } else {
            return false;
        };
        self.checkpoint_notice = Some((NoticeTone::Warning, reason.to_string()));
        cx.notify();
        true
    }

    // Checkpoint capture can outlast several Enter presses. Never replace the task
    // that owns the first prompt. Keep later messages separate until RPC is ready.
    fn defer_launch_input(&mut self, text: &str, kind: PiQueueKind, cx: &mut Context<Self>) -> bool {
        if self.launch.get_mut().is_none() || is_builtin_slash_command(text) {
            return false;
        }
        let text = self.scope_prompt_to_inspected_worker(text);
        if let Some(launch) = self.launch.get_mut() {
            launch.inputs.push(LaunchInput {
                kind,
                text,
                attachments: std::mem::take(&mut self.pending_attachments),
            });
        }
        self.jump_to_latest();
        cx.notify();
        true
    }

    fn deliver_launch_inputs(&mut self, inputs: Vec<LaunchInput>, cx: &mut Context<Self>) {
        let mut pending = inputs.into_iter();
        while let Some(input) = pending.next() {
            let sent = if !self.runner.is_running() {
                false
            } else if input.text.starts_with('/') {
                let mode = if input.kind == PiQueueKind::Steer { "steer" } else { "followUp" };
                self.runner.send_pi_mid_turn_command_with_images(input.text.clone(), mode, input.attachments.clone())
            } else if input.kind == PiQueueKind::FollowUp {
                self.runner.send_pi_follow_up_with_images(input.text.clone(), input.attachments.clone())
            } else if let Some((cmd, exclude)) = parse_bang_bash_command(&input.text) {
                self.runner.send_pi_mid_turn_bash(cmd, exclude)
            } else {
                self.runner.send_pi_steer_with_images(input.text.clone(), input.attachments.clone())
            };
            if !sent {
                if matches!(self.runner.snapshot().status, AgentRunStatus::Idle) {
                    self.send_prompt_with_attachments(input.text, input.attachments, cx);
                    if let Some(launch) = self.launch.get_mut() {
                        launch.inputs.extend(pending);
                    }
                    break;
                }
                let mut draft = input.text;
                let mut attachments = input.attachments;
                for rest in pending {
                    draft.push('\n');
                    draft.push_str(&rest.text);
                    attachments.extend(rest.attachments);
                }
                let current = self.composer_input.read(cx).value();
                if !current.is_empty() {
                    draft.push('\n');
                    draft.push_str(current);
                }
                attachments.append(&mut self.pending_attachments);
                self.pending_attachments = attachments;
                self.composer_input.update(cx, |editor, cx| editor.set_value(draft, cx));
                self.checkpoint_notice = Some((NoticeTone::Danger, "Could not send the remaining messages. Review the restored draft.".into()));
                break;
            }
        }
    }

    fn submit_composer(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.restoring { return; }
        let prompt = self.composer_input.read(cx).value().to_string();
        let trimmed = prompt.trim();
        if (trimmed.is_empty() && self.pending_attachments.is_empty())
            || self.runtime_command_blocked(trimmed, cx)
        {
            return;
        }
        self.close_all_popups(cx);
        self.completion_dismissed = false;
        self.completion_selected_idx = 0;
        self.composer_input.update(cx, |input, cx| input.clear(cx));
        if self.defer_launch_input(trimmed, PiQueueKind::Steer, cx) {
            return;
        }
        if self.is_pi_family()
            && self.runner.is_running()
            && !is_builtin_slash_command(trimmed)
            && let Some(wid) = self.inspected_subagent_id_for_native_steer()
        {
            if self.runner.send_steer_subagent(&wid, trimmed) {
                self.pending_attachments.clear();
            } else {
                self.composer_input.update(cx, |input, cx| input.set_value(prompt, cx));
                self.checkpoint_notice = Some((
                    NoticeTone::Danger,
                    "Failed to steer subagent: Emu RPC stdin is not connected.".to_string(),
                ));
            }
            cx.notify();
            return;
        }
        if self.is_pi_family()
            && self.runner.is_running()
            && !is_builtin_slash_command(trimmed)
        {
            if let Some((bash_cmd, exclude_ctx)) = parse_bang_bash_command(trimmed) {
                if !self.runner.send_pi_mid_turn_bash(bash_cmd, exclude_ctx) {
                    self.composer_input.update(cx, |input, cx| input.set_value(prompt, cx));
                    self.checkpoint_notice = Some((
                        NoticeTone::Danger,
                        "Failed to run bash command: active Emu RPC stdin is not connected."
                            .to_string(),
                    ));
                }
                cx.notify();
                return;
            }
            let scoped = self.scope_prompt_to_inspected_worker(trimmed);
            let attachments = self.pending_attachments.clone();
            let sent = if trimmed.starts_with('/') {
                self.runner
                    .send_pi_mid_turn_command_with_images(scoped, "steer", attachments)
            } else {
                self.runner.send_pi_steer_with_images(scoped, attachments)
            };
            if sent {
                self.jump_to_latest();
                self.pending_attachments.clear();
            } else if matches!(self.runner.snapshot().status, AgentRunStatus::Idle) {
                self.execute_prompt_or_command(prompt, window, cx);
            } else {
                self.composer_input.update(cx, |input, cx| input.set_value(prompt, cx));
                self.checkpoint_notice = Some((
                    NoticeTone::Danger,
                    "Failed to deliver steer: active Emu RPC stdin is not connected."
                        .to_string(),
                ));
            }
            cx.notify();
            return;
        }
        let prompt = if parse_bang_bash_command(trimmed).is_some() {
            prompt
        } else {
            self.scope_prompt_to_inspected_worker(&prompt)
        };
        self.execute_prompt_or_command(prompt, window, cx);
    }

    fn submit_pi_follow_up(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let prompt = self.composer_input.read(cx).value().to_string();
        let trimmed = prompt.trim();
        if trimmed.is_empty() && self.pending_attachments.is_empty() {
            return;
        }
        if self.is_pi_family() && self.is_running() && !is_builtin_slash_command(trimmed) {
            if self.runtime_command_blocked(trimmed, cx) {
                return;
            }
            self.close_all_popups(cx);
            self.completion_dismissed = false;
            self.completion_selected_idx = 0;
            self.composer_input.update(cx, |input, cx| input.clear(cx));
            if self.defer_launch_input(trimmed, PiQueueKind::FollowUp, cx) {
                return;
            }
            let scoped = self.scope_prompt_to_inspected_worker(trimmed);
            let attachments = self.pending_attachments.clone();
            let sent = if trimmed.starts_with('/') {
                self.runner
                    .send_pi_mid_turn_command_with_images(scoped, "followUp", attachments)
            } else {
                self.runner
                    .send_pi_follow_up_with_images(scoped, attachments)
            };
            if sent {
                self.jump_to_latest();
                self.pending_attachments.clear();
            } else if matches!(self.runner.snapshot().status, AgentRunStatus::Idle) {
                self.execute_prompt_or_command(prompt, window, cx);
            } else {
                self.composer_input.update(cx, |input, cx| input.set_value(prompt, cx));
                self.checkpoint_notice = Some((
                    NoticeTone::Danger,
                    "Failed to deliver follow-up: active Emu RPC stdin is not connected."
                        .to_string(),
                ));
            }
            cx.notify();
        } else {
            self.submit_composer(window, cx);
        }
    }

    fn active_interactive_pi_ui_request(&self) -> Option<PiExtensionUiRequest> {
        self.runner.pending_dialog(&self.dismissed_pi_ui_ids)
    }

    fn has_pending_interactive_pi_ui(&self) -> bool {
        self.active_interactive_pi_ui_request().is_some()
    }

    fn sync_pi_ui_state(
        &mut self,
        snap: &AgentTranscriptState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_req = snap.pending_dialog(&self.dismissed_pi_ui_ids);

        let Some(req) = active_req else {
            if self.pi_ui_active_request_id.take().is_some() {
                self.pi_ui_select_index = 0;
                self.pi_ui_input.update(cx, |input, cx| input.clear(cx));
                self.sync_composer_placeholder_for_worker(cx);
            }
            return;
        };

        if self.pi_ui_active_request_id.as_deref() == Some(req.id.as_str()) {
            return;
        }

        self.pi_ui_active_request_id = Some(req.id.clone());
        let (selectable_opts, allows_custom) = if req.method == PiExtensionUiMethod::Select {
            split_select_custom_option(&req.options)
        } else {
            (&[][..], false)
        };
        self.pi_ui_select_index = if selectable_opts.is_empty() {
            0
        } else {
            req.initial_index
                .unwrap_or(0)
                .min(selectable_opts.len().saturating_sub(1))
        };

        let is_editor = req.method == PiExtensionUiMethod::Editor;
        let placeholder = req
            .placeholder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| match req.method {
                PiExtensionUiMethod::Editor => "Edit response…".to_string(),
                PiExtensionUiMethod::Select => "Or type a custom answer…".to_string(),
                _ => "Type your answer…".to_string(),
            });
        let prefill = req.prefill.clone();
        let (min_h, max_h) = match req.method {
            PiExtensionUiMethod::Editor => (px(88.0), px(220.0)),
            PiExtensionUiMethod::Select => (px(28.0), px(96.0)),
            _ => (px(34.0), px(140.0)),
        };
        let submit_mode = if is_editor {
            SubmitMode::CmdEnter
        } else {
            SubmitMode::Enter
        };
        self.pi_ui_input.update(cx, |input, cx| {
            input.set_submit_mode(submit_mode, cx);
            input.set_height_bounds(min_h, max_h, cx);
            input.set_placeholder(placeholder, cx);
            if let Some(prefill_val) = prefill {
                input.set_value(prefill_val, cx);
            } else {
                input.clear(cx);
            }
        });
        self.sync_composer_placeholder_for_worker(cx);

        let should_auto_focus = !self.has_open_modal()
            && !self.customize_drawer_open
            && self.has_active_focus(window, cx);
        if should_auto_focus {
            match req.method {
                PiExtensionUiMethod::Input | PiExtensionUiMethod::Editor => {
                    let input_fh = self.pi_ui_input.read(cx).focus_handle(cx);
                    window.defer(cx, move |window, cx| {
                        window.focus(&input_fh, cx);
                    });
                }
                PiExtensionUiMethod::Select if selectable_opts.is_empty() && allows_custom => {
                    let input_fh = self.pi_ui_input.read(cx).focus_handle(cx);
                    window.defer(cx, move |window, cx| {
                        window.focus(&input_fh, cx);
                    });
                }
                PiExtensionUiMethod::Select | PiExtensionUiMethod::Confirm
                    if self.composer_input.read(cx).value().trim().is_empty() =>
                {
                    let root_fh = self.focus_handle.clone();
                    window.defer(cx, move |window, cx| {
                        window.focus(&root_fh, cx);
                    });
                }
                _ => {}
            }
        }
    }

    fn submit_pi_ui_response(
        &mut self,
        request_id: String,
        value: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.pi_ui_input.update(cx, |input, cx| input.clear(cx));
        self.pi_ui_active_request_id = None;
        self.pi_ui_select_index = 0;
        let sent = self.runner.respond_extension_ui(&request_id, value);
        if !sent {
            self.checkpoint_notice = Some((
                NoticeTone::Danger,
                "Could not deliver response: active Emu RPC session is no longer connected."
                    .to_string(),
            ));
        }
        let has_more_interactive = self.has_pending_interactive_pi_ui();
        self.sync_composer_placeholder_for_worker(cx);
        if !has_more_interactive
            && let Some(win) = window
        {
            self.focus_composer(win, cx);
        }
        cx.notify();
    }

    fn cancel_active_pi_ui_request(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(req) = self.active_interactive_pi_ui_request() {
            self.submit_pi_ui_response(req.id, None, window, cx);
            true
        } else {
            false
        }
    }

    fn dismiss_pi_ui_request(&mut self, request_id: String, cx: &mut Context<Self>) {
        self.dismissed_pi_ui_ids.insert(request_id.clone());
        self.runner
            .respond_extension_ui(&request_id, Some("ok".to_string()));
        cx.notify();
    }

    fn execute_prompt_or_command(
        &mut self,
        prompt: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() && self.pending_attachments.is_empty() {
            return;
        }

        if trimmed == "/attach" || trimmed == "/image" {
            self.open_image_attachment_picker(cx);
            return;
        }

        if trimmed == "/customize" || trimmed == "/surface" {
            self.toggle_customize_drawer(cx);
            return;
        }
        if trimmed == "/options" {
            self.toggle_config_drawer(cx);
            return;
        }
        if trimmed == "/settings" || trimmed.starts_with("/settings ") {
            let section = trimmed
                .strip_prefix("/settings")
                .map(str::trim)
                .unwrap_or("")
                .to_ascii_lowercase();
            let target_cat = match section.as_str() {
                "provider" | "providers" | "auth" | "keys" | "api" => {
                    Some(PiSettingsCategory::Providers)
                }
                "appearance" | "theme" => Some(PiSettingsCategory::Appearance),
                "model" | "models" | "prompt" | "prompts" | "system" => {
                    Some(PiSettingsCategory::Model)
                }
                "interaction" => Some(PiSettingsCategory::Interaction),
                "context" => Some(PiSettingsCategory::Context),
                "memory" => Some(PiSettingsCategory::Memory),
                "files" | "file" => Some(PiSettingsCategory::Files),
                "shell" => Some(PiSettingsCategory::Shell),
                "tools" | "tool" => Some(PiSettingsCategory::Tools),
                "tasks" | "task" => Some(PiSettingsCategory::Tasks),
                "plugins" | "plugin" | "extensions" => Some(PiSettingsCategory::InstalledPlugins),
                _ => None,
            };
            self.open_settings(target_cat.unwrap_or_default(), cx);
            return;
        }
        if trimmed == "/context" {
            self.open_context_modal(cx);
            return;
        }
        if trimmed == "/usage" {
            self.open_usage_modal(cx);
            return;
        }
        if trimmed == "/model" {
            self.toggle_model_picker(window, cx);
            return;
        }
        if trimmed == "/provider" || trimmed == "/providers" {
            self.toggle_provider_picker(window, cx);
            return;
        }
        if let Some(arg) = trimmed
            .strip_prefix("/provider ")
            .or_else(|| trimmed.strip_prefix("/providers "))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let needle = arg.to_ascii_lowercase();
            let summaries = summarize_pi_providers(
                &self.available_models,
                self.models_live_discovered,
                self.effective_provider(),
            );
            if let Some(matched) = summaries
                .iter()
                .find(|p| p.id.eq_ignore_ascii_case(&needle))
                .or_else(|| {
                    summaries.iter().find(|p| {
                        p.id.to_ascii_lowercase().contains(&needle)
                            || p.display_name.to_ascii_lowercase().contains(&needle)
                    })
                })
            {
                self.select_provider_with_model(
                    matched.id.clone(),
                    matched.default_model.clone(),
                    cx,
                );
            } else {
                self.select_provider_with_model(needle, None, cx);
            }
            cx.notify();
            return;
        }
        if trimmed == "/login" || trimmed.starts_with("/login ") {
            let args_raw = trimmed
                .strip_prefix("/login")
                .map(str::trim)
                .unwrap_or("");
            if args_raw.is_empty() {
                self.checkpoint_notice = Some((
                    NoticeTone::Warning,
                    "Usage: /login <provider> (e.g. /login openai, /login openai-codex, /login anthropic, /login github-copilot) — opens a terminal for OAuth or API-key login.".to_string(),
                ));
                cx.notify();
                return;
            }
            let cfg = self.agent_config(cx);
            let Some(bin) = resolve_agent_binary_with_config(self.backend, &cfg) else {
                self.checkpoint_notice = Some((
                    NoticeTone::Warning,
                    "Emu (`pi`) binary not found on PATH.".to_string(),
                ));
                cx.notify();
                return;
            };
            let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
            let mut parts = vec![quote(&bin.display().to_string())];
            if term_core::is_omp_binary(&bin) {
                parts.push("login".to_string());
            } else {
                parts.push("auth".to_string());
                parts.push("login".to_string());
            }
            for token in args_raw.split_whitespace() {
                parts.push(quote(token));
            }
            let command = parts.join(" ");
            self.checkpoint_notice = Some((
                NoticeTone::Success,
                format!(
                    "Opened terminal to run `pi auth login {args_raw}` — finish sign-in there, then pick a model in /model or send your next prompt."
                ),
            ));
            cx.emit(AgentViewEvent::RunInTerminal {
                label: format!("Login ({args_raw})"),
                command,
            });
            cx.notify();
            return;
        }
        if trimmed == "/clear" || trimmed == "/new" {
            self.open_chat(None, cx);
            return;
        }
        if trimmed == "/diff" {
            cx.emit(AgentViewEvent::OpenDiff(self.cwd.clone()));
            return;
        }
        if trimmed == "/scm" || trimmed == "/commit" {
            cx.emit(AgentViewEvent::OpenScm(self.cwd.clone()));
            return;
        }
        if trimmed == "/history" {
            self.toggle_history(window, cx);
            return;
        }
        if trimmed == "/recap" {
            self.recap_open = true;
            cx.notify();
            return;
        }
        if trimmed == "/export" {
            self.export_transcript(cx);
            return;
        }
        if trimmed == "/stop" {
            if self.is_running() {
                self.stop_active_run(cx);
            }
            return;
        }
        if let Some(custom_instructions) = term_core::parse_slash_compact_command(trimmed) {
            if self.is_pi_family()
                && self.runner.is_running()
                && self
                    .runner
                    .send_compact_with_instructions(custom_instructions)
            {
                self.dismissed_compaction_sig = None;
                cx.notify();
                return;
            }
            let snap = self.runner.snapshot();
            if snap.items.is_empty() && snap.session_id.is_none() {
                self.checkpoint_notice = Some((
                    NoticeTone::Warning,
                    "Nothing to compact yet — start a conversation first.".to_string(),
                ));
                cx.notify();
            } else if self.is_pi_family() {
                self.dismissed_compaction_sig = None;
                self.send_prompt_text(trimmed.to_string(), cx);
            } else {
                self.send_prompt_text(
                    "/compact Summarize our progress, key decisions, modified files, and remaining steps concisely so we can continue with a clean context window.".to_string(),
                    cx,
                );
            }
            return;
        }
        let attachments = std::mem::take(&mut self.pending_attachments);
        self.send_prompt_with_attachments(prompt, attachments, cx);
    }

    fn send_prompt_text(&mut self, prompt: String, cx: &mut Context<Self>) {
        self.send_prompt_with_attachments(prompt, Vec::new(), cx);
    }

    fn send_prompt_with_attachments(
        &mut self,
        prompt: String,
        attachments: Vec<AgentImageAttachment>,
        cx: &mut Context<Self>,
    ) {
        if let Some(launch) = self.launch.get_mut() {
            launch.inputs.push(LaunchInput { kind: PiQueueKind::Steer, text: prompt, attachments });
            cx.notify();
            return;
        }
        self.checkpoint_summary = None;
        self.checkpoint_notice = None;
        self.error_banner = None;
        self.pending_handoff = None;
        self.model_override_active = false;
        self.jump_to_latest();

        let cwd = self.cwd.clone();
        let backend = self.backend;
        let mode = self.mode;
        let effort = self.effort;

        self._checkpoint_task = None;
        let capture = cx.spawn(async move |this, cx| {
            let (cwd, checkpoint) = cx
                .background_executor()
                .spawn(async move {
                    let checkpoint = capture_turn_checkpoint(&cwd);
                    (cwd, checkpoint)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(launch) = view.launch.take() else { return };
                view.last_checkpoint = checkpoint;
                let mut agent_config =
                    chat_launch_config(view.agent_config(cx), view.chat_model.as_ref());
                agent_config.protocol_mode = view.effective_protocol_mode(&agent_config);
                if let Err(err) = view.runner.send_prompt_with_attachments(
                    backend,
                    mode,
                    effort,
                    &cwd,
                    launch.prompt,
                    launch.attachments,
                    &agent_config,
                ) {
                    tracing::error!("Failed to launch coding agent: {}", err);
                    view.error_banner = Some(format!(
                        "Failed to launch {}: {err}",
                        backend.display_name()
                    ));
                    view._elapsed_tick_task = None;
                } else {
                    view.start_elapsed_tick_task(cx);
                }
                view.render_snapshot = None;
                view.deliver_launch_inputs(launch.inputs, cx);
                if view.transcript_window.auto_follow {
                    view.scroll_handle.scroll_to_bottom();
                }
                cx.notify();
            });
        });
        self.render_snapshot = None;
        self.launch.replace(Some(PendingLaunch { _capture: capture, prompt, attachments, inputs: Vec::new() }));
        cx.emit(AgentViewEvent::RefreshLiveChats);

        cx.notify();
    }

    fn close_transcript_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.matches.clear();
        self.find.match_ids.clear();
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn scroll_to_item_id(&mut self, target_id: Uuid, cx: &mut Context<Self>) {
        // Find searches the main conversation, even when opened from a worker.
        self.return_to_main_thread(cx);
        self.transcript_window.auto_follow = false;
        self.transcript_window.pending_scroll_item_id = None;
        if let Some(&child_idx) = self.rendered_item_child_indices.borrow().get(&target_id) {
            self.scroll_handle.scroll_to_item(child_idx);
        } else {
            self.transcript_window.pending_scroll_item_id = Some(target_id);
        }
    }

    fn scroll_to_active_find_match(&mut self, cx: &mut Context<Self>) {
        let snap = self.render_snapshot.get_or_insert_with(|| self.runner.snapshot());
        self.find.refresh(&snap.items, cx);
        self.step_transcript_find(0, cx);
    }

    fn step_transcript_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.find.matches.len() as isize;
        if len == 0 {
            self.transcript_window.pending_scroll_item_id = None;
        } else {
            let next = (self.find.active_match_idx as isize + delta).rem_euclid(len) as usize;
            self.find.active_match_idx = next;
            self.scroll_to_item_id(self.find.matches[next], cx);
        }
        cx.notify();
    }

    fn handle_find_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if ks.key == "escape" {
            self.close_transcript_find(window, cx);
            cx.stop_propagation();
            return;
        }
        if ks.key == "enter"
            && ks.modifiers.shift
            && !ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt
        {
            self.step_transcript_find(-1, cx);
            cx.stop_propagation();
        }
    }

    fn toggle_recap(&mut self, cx: &mut Context<Self>) {
        self.recap_open = !self.recap_open;
        cx.notify();
    }

    fn copy_recap(&mut self, recap: &ThreadRecap, cx: &mut Context<Self>) {
        let text = format_recap_clipboard_text(recap);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.recap_copied = true;
        self._recap_copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.recap_copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn export_transcript(&mut self, cx: &mut Context<Self>) {
        let snap = self.runner.snapshot();
        if snap.items.is_empty() {
            self.checkpoint_notice = Some((
                NoticeTone::Warning,
                "Nothing to export yet — start a conversation first.".to_string(),
            ));
            cx.notify();
            return;
        }
        let title = auto_title_from_items(&snap.items);
        let backend = self.backend;
        let cwd = self.cwd.clone();
        let items = snap.items;
        let markdown = format_transcript_markdown(&title, backend, &items);
        cx.write_to_clipboard(ClipboardItem::new_string(markdown));

        self._export_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { export_transcript_markdown(&cwd, &title, backend, &items) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.checkpoint_notice = Some(match res {
                    Ok(path) => (
                        NoticeTone::Success,
                        format!(
                            "Exported transcript & copied Markdown: {}",
                            shorten_home(&path)
                        ),
                    ),
                    Err(err) => (
                        NoticeTone::Danger,
                        format!("Copied Markdown, but file export failed: {err}"),
                    ),
                });
                cx.notify();
            });
        }));
    }

    fn effective_protocol_mode(&self, cfg: &AgentHarnessSettings) -> AgentProtocolMode {
        self.protocol_override.unwrap_or(cfg.protocol_mode)
    }

    fn effective_transport(&self, cfg: &AgentHarnessSettings) -> EffectiveAgentTransport {
        resolve_effective_transport(self.backend, self.effective_protocol_mode(cfg), cfg)
    }

    fn set_protocol_override(&mut self, mode: AgentProtocolMode, cx: &mut Context<Self>) {
        let cfg = self.agent_config(cx);
        let next = if mode == cfg.protocol_mode {
            None
        } else {
            Some(mode)
        };
        if self.protocol_override != next {
            self.protocol_override = next;
            if !self.runner.is_running() {
                self.runner.stop();
            }
            cx.notify();
        }
    }

    fn launch_cli_in_terminal(&mut self, cx: &mut Context<Self>) {
        let cfg = self.agent_config(cx);
        let Some(binary_path) = resolve_agent_binary_with_config(self.backend, &cfg) else {
            self.checkpoint_notice = Some((
                NoticeTone::Warning,
                format!(
                    "{} CLI (`{}`) was not found in PATH.",
                    self.backend.display_name(),
                    self.backend.binary_name()
                ),
            ));
            cx.notify();
            return;
        };
        let command = self.backend.interactive_terminal_command(
            &binary_path,
            self.mode,
            self.active_session_id().as_deref(),
        );
        cx.emit(AgentViewEvent::RunInTerminal {
            label: format!("{} CLI", self.backend.short_label()),
            command,
        });
    }

    fn set_backend(&mut self, backend: AgentBackend, cx: &mut Context<Self>) {
        if self.backend != backend {
            let prev = self.backend;
            self.backend = backend;
            let next_placeholder = composer_placeholder_for_backend(backend);
            self.composer_input.update(cx, |input, cx| {
                input.set_placeholder(next_placeholder, cx);
            });
            if !self.runner.is_running() {
                self.runner.stop();
            }
            self.runner.clear_session_id();
            let snap = self.runner.snapshot();
            if !snap.items.is_empty() {
                self.pending_handoff = Some((prev, backend));
            }
            if is_pi_family_backend(backend) {
                self.model_override_active = false;
                self.refresh_available_models(cx);
            } else {
                self.stock_pi = false;
                self.models_loading = false;
            }
            cx.emit(AgentViewEvent::StateChanged {
                pane_id: self.pane_id,
                backend: self.backend,
                mode: self.mode,
                effort: self.effort,
                session_id: None,
                running: self.runner.is_running(),
            });
            cx.notify();
        }
    }

    fn set_mode(&mut self, mode: AgentMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            let tool_approval = self.agent_config(cx).pi.interaction.tool_approval;
            self.runner
                .update_active_policy_mode(self.mode, &tool_approval);
            cx.emit(AgentViewEvent::StateChanged {
                pane_id: self.pane_id,
                backend: self.backend,
                mode: self.mode,
                effort: self.effort,
                session_id: self.active_session_id(),
                running: self.runner.is_running(),
            });
            cx.notify();
        }
    }

    fn set_effort(&mut self, effort: AgentEffort, cx: &mut Context<Self>) {
        if self.effort != effort {
            self.effort = effort;
            cx.emit(AgentViewEvent::StateChanged {
                pane_id: self.pane_id,
                backend: self.backend,
                mode: self.mode,
                effort: self.effort,
                session_id: self.active_session_id(),
                running: self.runner.is_running(),
            });
            cx.notify();
        }
    }

    fn agent_config(&self, cx: &Context<Self>) -> AgentHarnessSettings {
        cx.try_global::<AppThemeState>()
            .map(|state| state.settings.agent_config.clone())
            .unwrap_or_default()
    }

    fn update_agent_config(
        &mut self,
        mutate: impl FnOnce(&mut AgentHarnessSettings),
        cx: &mut Context<Self>,
    ) {
        let prev = self.agent_config(cx);
        let mut cfg = prev.clone();
        mutate(&mut cfg);
        if cfg.thinking_visibility != prev.thinking_visibility {
            match cfg.thinking_visibility {
                ThinkingVisibility::Hidden => {
                    cfg.pi.hide_thinking_block = true;
                    cfg.pi.model.expand_thinking_blocks = false;
                    self.surface_config.thinking_style = AgentThinkingStyle::Hidden;
                }
                ThinkingVisibility::Expanded => {
                    cfg.pi.hide_thinking_block = false;
                    cfg.pi.model.expand_thinking_blocks = true;
                    self.surface_config.thinking_style = AgentThinkingStyle::Expanded;
                }
                ThinkingVisibility::Collapsed => {
                    cfg.pi.hide_thinking_block = false;
                    cfg.pi.model.expand_thinking_blocks = false;
                    self.surface_config.thinking_style = AgentThinkingStyle::TernNarrative;
                }
            }
        }
        if cfg.show_context_hud != prev.show_context_hud {
            self.surface_config.segments.show_context_meter = cfg.show_context_hud;
        }
        if cfg.show_token_cost != prev.show_token_cost {
            self.surface_config.segments.show_cost_pill = cfg.show_token_cost;
        }
        if cfg.compact_transcript != prev.compact_transcript {
            self.surface_config.density = if cfg.compact_transcript {
                AgentLayoutDensity::Compact
            } else {
                AgentLayoutDensity::Balanced
            };
            cfg.pi.appearance.tight_layout = cfg.compact_transcript;
        }
        cfg.sanitize();
        let _ = term_core::write_emu_settings_overlay(&cfg.pi);
        cx.emit(AgentViewEvent::UpdateAgentConfig(Box::new(cfg)));
        cx.notify();
    }

    fn mutate_agent_surface(
        &mut self,
        mutate: impl FnOnce(&mut AgentSurfaceConfig),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.surface_config.clone();
        mutate(&mut next);
        next.sanitize();
        next.preset = next.matching_preset();
        self.surface_config = next.clone();
        cx.emit(AgentViewEvent::UpdateAgentSurface(next));
        cx.notify();
    }

    fn sync_live_pi_rpc_changes(&mut self, prev_pi: &PiSettings, next_pi: &PiSettings, cx: &mut Context<Self>) {
        if next_pi.interaction.tool_approval != prev_pi.interaction.tool_approval {
            self.runner
                .update_active_policy_mode(self.mode, &next_pi.interaction.tool_approval);
        }
        if !self.is_pi_family() || !self.runner.is_running() {
            return;
        }
        // Provider/model defaults seed new chats only; only the owning picker sends set_model.
        if next_pi.steering_mode != prev_pi.steering_mode {
            let _ = self.runner.send_pi_steering_mode(next_pi.steering_mode);
        }
        if next_pi.follow_up_mode != prev_pi.follow_up_mode {
            let _ = self.runner.send_pi_follow_up_mode(next_pi.follow_up_mode);
        }
        if next_pi.compaction.enabled != prev_pi.compaction.enabled {
            let _ = self.runner.send_pi_auto_compaction(next_pi.compaction.enabled);
        }
        if next_pi.retry.enabled != prev_pi.retry.enabled {
            let _ = self.runner.send_pi_auto_retry(next_pi.retry.enabled);
        }
        if next_pi.default_thinking_level != prev_pi.default_thinking_level {
            let new_level = next_pi.default_thinking_level;
            self.thinking_override_active = true;
            self.discovered_active_thinking = Some(new_level);
            self.set_effort(effort_for_pi_thinking(new_level), cx);
            let _ = self.runner.send_pi_thinking_level(new_level);
        }
    }

    pub(crate) fn apply_external_pi_settings_sync(
        &mut self,
        prev_pi: &PiSettings,
        next_pi: &PiSettings,
        next_surface: &AgentSurfaceConfig,
        cx: &mut Context<Self>,
    ) {
        self.surface_config = next_surface.clone().sanitized();
        self.sync_live_pi_rpc_changes(prev_pi, next_pi, cx);
        cx.notify();
    }

    fn mutate_pi_settings(
        &mut self,
        mutate: impl FnOnce(&mut PiSettings),
        cx: &mut Context<Self>,
    ) {
        let mut next_cfg = self.agent_config(cx);
        let prev_pi = next_cfg.pi.clone();
        let prev_effective_thinking = self.effective_thinking_level(&next_cfg);
        mutate(&mut next_cfg.pi);
        next_cfg.sanitize();
        let appearance_changed = next_cfg.pi.appearance != prev_pi.appearance;
        if appearance_changed {
            self.surface_config
                .apply_from_pi_appearance(&next_cfg.pi.appearance);
        }
        if next_cfg.pi.hide_thinking_block != prev_pi.hide_thinking_block
            || next_cfg.pi.model.expand_thinking_blocks != prev_pi.model.expand_thinking_blocks
        {
            if next_cfg.pi.hide_thinking_block {
                self.surface_config.thinking_style = AgentThinkingStyle::Hidden;
                next_cfg.thinking_visibility = ThinkingVisibility::Hidden;
            } else if next_cfg.pi.model.expand_thinking_blocks {
                self.surface_config.thinking_style = AgentThinkingStyle::Expanded;
                next_cfg.thinking_visibility = ThinkingVisibility::Expanded;
            } else {
                self.surface_config.thinking_style = AgentThinkingStyle::TernNarrative;
                next_cfg.thinking_visibility = ThinkingVisibility::Collapsed;
            }
        }
        if next_cfg.pi.model.omit_thinking_summaries != prev_pi.model.omit_thinking_summaries {
            self.surface_config.omit_thinking_summaries =
                next_cfg.pi.model.omit_thinking_summaries;
        }
        if next_cfg.pi.model.system_prompt_override != prev_pi.model.system_prompt_override
            || next_cfg.pi.model.tool_prompt_overrides != prev_pi.model.tool_prompt_overrides
        {
            let _ = term_core::write_emu_prompts_overlay(&next_cfg.pi.model);
        }
        let _ = term_core::write_emu_settings_overlay(&next_cfg.pi);
        self.sync_live_pi_rpc_changes(&prev_pi, &next_cfg.pi, cx);
        if pi_thinking_settings_changed(&prev_pi, &next_cfg.pi, prev_effective_thinking) {
            let new_level = next_cfg.pi.default_thinking_level;
            self.thinking_override_active = true;
            self.discovered_active_thinking = Some(new_level);
            self.set_effort(effort_for_pi_thinking(new_level), cx);
            if self.is_pi_family() && self.runner.is_running() {
                let _ = self.runner.send_pi_thinking_level(new_level);
            }
        }
        cx.emit(AgentViewEvent::UpdateAgentConfig(Box::new(next_cfg)));
        cx.notify();
    }

    fn refresh_config_discovery(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        self.config_loading = true;
        self._config_discovery_task = Some(cx.spawn(async move |this, cx| {
            let discovery = cx
                .background_executor()
                .spawn(async move { discover_agent_configs(&cwd) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.config_discovery = discovery;
                view.config_loading = false;
                cx.notify();
            });
        }));
        let cwd_for_pi = self.cwd.clone();
        self.pi_resources_loading = true;
        self._pi_resources_task = Some(cx.spawn(async move |this, cx| {
            let resources = cx
                .background_executor()
                .spawn(async move { discover_pi_resources(&cwd_for_pi) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.pi_resources = resources;
                view.pi_resources_loading = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_config_drawer(&mut self, cx: &mut Context<Self>) {
        if self.config_drawer_open {
            self.config_drawer_open = false;
        } else {
            self.customize_drawer_open = false;
            self.history_open = false;
            self.config_drawer_open = true;
            self.refresh_config_discovery(cx);
        }
        cx.notify();
    }

    fn toggle_fold_group(&mut self, group_key: Uuid, cx: &mut Context<Self>) {
        if self.all_tools_expanded {
            self.all_tools_expanded = false;
            self.expanded_fold_groups.remove(&group_key);
        } else if !self.expanded_fold_groups.remove(&group_key) {
            self.expanded_fold_groups.insert(group_key);
        }
        cx.notify();
    }

    fn toggle_transcript_item(&mut self, item_id: Uuid) {
        if self.inspected_worker_id.is_some() {
            if !self.worker_item_toggles.remove(&item_id) {
                self.worker_item_toggles.insert(item_id);
            }
        } else {
            self.runner.toggle_item_collapsed(item_id);
        }
    }

    fn toggle_all_tool_folds(&mut self, cx: &mut Context<Self>) {
        if self.all_tools_expanded || !self.expanded_fold_groups.is_empty() {
            self.all_tools_expanded = false;
            self.expanded_fold_groups.clear();
        } else {
            self.all_tools_expanded = true;
        }
        cx.notify();
    }

    fn handle_view_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if !self.history_open && is_ctrl_c_exit_keystroke(ks) {
            self.close_all_modals(cx);
            self.close_all_popups(cx);
            self.stop();
            cx.emit(AgentViewEvent::SwitchToTerminal(self.pane_id));
            cx.stop_propagation();
            return;
        }
        if ks.modifiers.control && !ks.modifiers.platform && !ks.modifiers.alt
            && !ks.modifiers.shift && ks.key == "r" {
            self.toggle_history(Some(window), cx);
            cx.stop_propagation();
            return;
        }
        if self.history_open {
            if ks.key == "escape" {
                self.close_history(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if ks.key == "escape" {
            if self.customize_drawer_open {
                self.customize_drawer_open = false;
                self.focus_composer(window, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.has_open_modal() {
                self.close_all_modals(cx);
                self.focus_composer(window, cx);
                cx.stop_propagation();
                return;
            }
            if self.has_open_popup() {
                self.close_all_popups(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.inspected_worker_id.is_some() {
                self.return_to_main_thread(cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.model_picker_open
            && !ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            let query = self.model_picker_search_input.read(cx).value().to_string();
            let filtered = filter_available_models(
                &self.available_models,
                &query,
                self.model_picker_provider_filter.as_deref(),
            );
            let len = filtered.len();
            match ks.key.as_str() {
                "up" if len > 0 => {
                    self.pi_model_picker_selected =
                        step_picker_selection(self.pi_model_picker_selected, len, false);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "down" if len > 0 => {
                    self.pi_model_picker_selected =
                        step_picker_selection(self.pi_model_picker_selected, len, true);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "enter" if len > 0 => {
                    let idx = self.pi_model_picker_selected.min(len - 1);
                    if let Some(entry) = filtered.get(idx) {
                        let provider_id = entry.provider.clone();
                        let model_id = entry.id.clone();
                        self.apply_selected_model(provider_id, model_id, cx);
                        self.model_picker_open = false;
                        self.focus_composer(window, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        if self.provider_picker_open
            && !ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            let query = self
                .provider_picker_search_input
                .read(cx)
                .value()
                .to_string();
            let summaries = summarize_pi_providers(
                &self.available_models,
                self.models_live_discovered,
                self.effective_provider(),
            );
            let filtered = filter_providers(&summaries, &query);
            let len = filtered.len();
            match ks.key.as_str() {
                "up" if len > 0 => {
                    self.pi_provider_picker_selected =
                        step_picker_selection(self.pi_provider_picker_selected, len, false);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "down" if len > 0 => {
                    self.pi_provider_picker_selected =
                        step_picker_selection(self.pi_provider_picker_selected, len, true);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "enter" if len > 0 => {
                    let idx = self.pi_provider_picker_selected.min(len - 1);
                    if let Some(prov) = filtered.get(idx) {
                        let provider_id = prov.id.clone();
                        let preferred = prov.default_model.clone();
                        self.select_provider_with_model(provider_id, preferred, cx);
                        self.provider_picker_open = false;
                        self.focus_composer(window, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        if self.has_open_modal() {
            return;
        }
        if !self.customize_drawer_open
            && !self.has_open_popup()
            && let Some(req) = self.active_interactive_pi_ui_request()
        {
            let find_focused =
                self.find.open && self.find.input.read(cx).focus_handle(cx).is_focused(window);
            let pi_input_focused = self
                .pi_ui_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            let composer_focused = self
                .composer_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            let no_mods = !ks.modifiers.platform
                && !ks.modifiers.control
                && !ks.modifiers.alt
                && !ks.modifiers.shift;

            if !find_focused {
                if ks.key == "escape" && !pi_input_focused {
                    self.cancel_active_pi_ui_request(Some(window), cx);
                    cx.stop_propagation();
                    return;
                }
                if !composer_focused {
                    match req.method {
                        PiExtensionUiMethod::Select => {
                            let (selectable, allows_custom) =
                                split_select_custom_option(&req.options);
                            if pi_input_focused {
                                if ks.key == "up"
                                    && no_mods
                                    && self.pi_ui_input.read(cx).value().is_empty()
                                    && !selectable.is_empty()
                                {
                                    self.pi_ui_select_index = selectable.len() - 1;
                                    window.focus(&self.focus_handle, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                    return;
                                }
                            } else if no_mods {
                                match ks.key.as_str() {
                                    "up" if !selectable.is_empty() => {
                                        self.pi_ui_select_index = step_picker_selection(
                                            self.pi_ui_select_index,
                                            selectable.len(),
                                            false,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                        return;
                                    }
                                    "down" if !selectable.is_empty() => {
                                        if allows_custom
                                            && self.pi_ui_select_index + 1 >= selectable.len()
                                        {
                                            self.pi_ui_input.update(cx, |i, cx| {
                                                i.focus(window, cx);
                                            });
                                        } else {
                                            self.pi_ui_select_index = step_picker_selection(
                                                self.pi_ui_select_index,
                                                selectable.len(),
                                                true,
                                            );
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                        return;
                                    }
                                    "tab" if allows_custom => {
                                        self.pi_ui_input
                                            .update(cx, |i, cx| i.focus(window, cx));
                                        cx.stop_propagation();
                                        cx.notify();
                                        return;
                                    }
                                    "enter" if !selectable.is_empty() => {
                                        let idx =
                                            self.pi_ui_select_index.min(selectable.len() - 1);
                                        let picked = selectable[idx].clone();
                                        self.submit_pi_ui_response(
                                            req.id,
                                            Some(picked),
                                            Some(window),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                        return;
                                    }
                                    key if key.len() == 1
                                        && matches!(key.as_bytes()[0], b'1'..=b'9') =>
                                    {
                                        let idx = (key.as_bytes()[0] - b'1') as usize;
                                        if let Some(picked) = selectable.get(idx) {
                                            self.submit_pi_ui_response(
                                                req.id,
                                                Some(picked.clone()),
                                                Some(window),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                            return;
                                        } else if allows_custom && idx == selectable.len() {
                                            self.pi_ui_input
                                                .update(cx, |i, cx| i.focus(window, cx));
                                            cx.stop_propagation();
                                            cx.notify();
                                            return;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        PiExtensionUiMethod::Confirm if !pi_input_focused && no_mods => {
                            match ks.key.as_str() {
                                "enter" | "y" => {
                                    self.submit_pi_ui_response(
                                        req.id,
                                        Some("true".to_string()),
                                        Some(window),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                    return;
                                }
                                "n" => {
                                    self.submit_pi_ui_response(
                                        req.id,
                                        Some("false".to_string()),
                                        Some(window),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                    return;
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if ks.key.eq_ignore_ascii_case("o")
            && ks.modifiers.control
            && !ks.modifiers.platform
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            self.toggle_all_tool_folds(cx);
            cx.stop_propagation();
            return;
        }
        if ks.key == "tab"
            && ks.modifiers.shift
            && !ks.modifiers.control
            && !ks.modifiers.platform
            && !ks.modifiers.alt
        {
            let find_focused = self.find.input.read(cx).focus_handle(cx).is_focused(window);
            let pi_ui_focused = self
                .pi_ui_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            if !find_focused && !pi_ui_focused {
                self.set_mode(self.mode.next(), cx);
                cx.stop_propagation();
            }
        }
    }

    fn open_workspace_file(&mut self, raw_path: &str, cx: &mut Context<Self>) {
        let resolved = resolve_workspace_path(&self.cwd, raw_path);
        cx.emit(AgentViewEvent::OpenFile(resolved));
    }

    fn resolve_artifact_disk_path(&self, raw: &Path) -> PathBuf {
        resolve_artifact_path_against_cwd(&self.cwd, raw)
    }

    fn ensure_artifact_file_loaded(&mut self, raw_path: &Path, cx: &mut Context<Self>) {
        let resolved = self.resolve_artifact_disk_path(raw_path);
        if self.artifact_cache.contains_key(&resolved) {
            return;
        }
        self.artifact_cache
            .insert(resolved.clone(), ArtifactLoadState::Loading);
        let read_path = resolved.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read_artifact_file_bounded(&read_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.artifact_cache.insert(resolved, result);
                cx.notify();
            });
        })
        .detach();
    }

    fn preload_visible_artifacts(
        &mut self,
        snap: &AgentTranscriptState,
        entries: &[TranscriptRenderEntry],
        cx: &mut Context<Self>,
    ) {
        for &idx in entries.iter().flat_map(TranscriptRenderEntry::visible_indices) {
            let TranscriptItem::ToolCall {
                name,
                summary,
                input,
                output,
                ..
            } = &snap.items[idx]
            else {
                continue;
            };
            if let Some(artifact) =
                parse_artifact_tool_call(name, summary, input, output.as_deref())
                && let Some(path) = artifact.file_path
                && artifact.inline_content.is_none()
                && !is_raster_image_format(&artifact.format)
            {
                self.ensure_artifact_file_loaded(&path, cx);
            }
        }
    }

    fn open_artifact_externally(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let resolved = self.resolve_artifact_disk_path(&path);
        cx.background_executor()
            .spawn(async move {
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(&resolved).spawn();
                #[cfg(target_os = "linux")]
                let _ = std::process::Command::new("xdg-open")
                    .arg(&resolved)
                    .spawn();
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", ""])
                    .arg(&resolved)
                    .spawn();
            })
            .detach();
    }

    fn toggle_artifact_source_view(&mut self, item_id: Uuid, cx: &mut Context<Self>) {
        if !self.artifact_source_view.remove(&item_id) {
            self.artifact_source_view.insert(item_id);
        }
        cx.notify();
    }

    fn resolve_permission_prompt(
        &mut self,
        prompt_id: String,
        decision: &str,
        cx: &mut Context<Self>,
    ) {
        self.runner.resolve_permission(&prompt_id, decision);
        cx.notify();
    }

    fn inject_handoff_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from_backend, to_backend)) = self.pending_handoff.take() else {
            return;
        };
        let snap = self.runner.snapshot();
        let recap_text = format_provider_handoff_context(from_backend, to_backend, &snap.items);
        let existing = self.composer_input.read(cx).value().to_string();
        let combined = if existing.trim().is_empty() {
            recap_text
        } else {
            format!("{recap_text}\n\n{}", existing.trim_start())
        };
        self.composer_input.update(cx, |input, cx| {
            input.set_value(combined, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn render_backend_popover_card(
        &self,
        id_prefix: &'static str,
        pane_key: u64,
        bt: &BezelTheme,
        get_popup: fn(&mut Self) -> &mut Popup<()>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let hover_bg = bt.element_hover;
        let cfg = self.agent_config(cx);
        let active_proto = self.effective_protocol_mode(&cfg);
        let active_backend = self.backend;
        let mut card = popover::popover_card(bt)
            .w(px(264.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(popover::menu_heading(bt, "Coding Agent"));

        for &backend in AgentBackend::ENABLED {
            let selected = self.backend == backend;
            let info = self.detected.iter().find(|d| d.backend == backend);
            let installed = info.is_some_and(DetectedAgent::is_installed);
            let acp_ready = info.is_some_and(|d| d.acp_available);
            let proto_hint = if !installed {
                "missing"
            } else if backend.is_pi_family() && acp_ready {
                "RPC · ACP"
            } else if backend.is_pi_family() {
                "RPC · CLI"
            } else if acp_ready {
                "ACP · CLI"
            } else {
                "CLI"
            };
            card = card.child(
                popover::menu_row(bt, selected, None)
                    .id(SharedString::from(format!(
                        "{id_prefix}-{pane_key}-{}",
                        backend.binary_name()
                    )))
                    .justify_between()
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .when(!installed, |el| el.opacity(0.55))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        popover::close_popup(this, cx, get_popup);
                        this.set_backend(backend, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(
                                bicons::icon(backend_glyph(backend))
                                    .size(px(12.5))
                                    .text_color(if selected {
                                        bt.accent
                                    } else {
                                        bt.text_muted
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(backend.display_name()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_none()
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(proto_hint),
                            )
                            .child(status_dot(if installed {
                                bt.success
                            } else {
                                bt.text_faint.opacity(0.4)
                            }))
                            .when(selected, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(11.5))
                                        .text_color(bt.accent),
                                )
                            }),
                    ),
            );
        }

        // Transport mode selector (Auto / ACP / CLI)
        let proto_row = div()
            .w_full()
            .px(px(6.0))
            .py(px(3.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .children(AgentProtocolMode::ALL.iter().copied().map(|mode| {
                let selected = active_proto == mode;
                div()
                    .id(SharedString::from(format!(
                        "{id_prefix}-proto-{pane_key}-{}",
                        mode.label()
                    )))
                    .flex_1()
                    .h(px(23.0))
                    .rounded(px(6.0))
                    .bg(if selected {
                        bt.accent.opacity(0.16)
                    } else {
                        bt.surface_raised.opacity(0.45)
                    })
                    .border_1()
                    .border_color(if selected {
                        bt.accent.opacity(0.6)
                    } else {
                        bt.border_faint
                    })
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::text(mode.description(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_protocol_override(mode, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected { bt.accent } else { bt.text_muted })
                            .child(mode.label()),
                    )
            }));

        card = card
            .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(bt.border_faint))
            .child(popover::menu_heading(bt, "Transport"))
            .child(proto_row)
            .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(bt.border_faint))
            .child(
                popover::menu_row(bt, false, None)
                    .id(SharedString::from(format!(
                        "{id_prefix}-open-cli-{pane_key}"
                    )))
                    .justify_between()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        popover::close_popup(this, cx, get_popup);
                        this.launch_cli_in_terminal(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                bicons::icon(glyph::Terminal)
                                    .size(px(12.5))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(bt.text)
                                    .child(format!(
                                        "Open {} CLI in Terminal",
                                        active_backend.short_label()
                                    )),
                            ),
                    ),
            );

        popover::dismiss_on_out(card, get_popup, cx)
    }

    fn render_mode_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let mut card = popover::popover_card(bt)
            .w(px(196.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pr(px(4.0))
                    .child(popover::menu_heading(bt, "Permission Mode"))
                    .child(popover::kbd_hint(bt, "⇧Tab")),
            );

        for &mode in AgentMode::ALL {
            let selected = self.mode == mode;
            let dot_color = mode_dot_color(mode, bt);
            card = card.child(
                popover::menu_row(bt, selected, None)
                    .id(SharedString::from(format!(
                        "agent-mode-opt-{pane_key}-{}",
                        mode.label()
                    )))
                    .justify_between()
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        popover::close_popup(this, cx, |v| &mut v.composer_mode_popup);
                        this.set_mode(mode, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(status_dot(dot_color))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(bt.text)
                                    .child(mode.label()),
                            ),
                    )
                    .when(selected, |el| {
                        el.child(
                            bicons::icon(glyph::Check)
                                .size(px(11.5))
                                .text_color(bt.accent),
                        )
                    }),
            );
        }

        let dismissed = popover::dismiss_on_out(card, |v| &mut v.composer_mode_popup, cx);
        popover::anchored_menu_below(
            SharedString::from(format!("agent-top-mode-pop-{pane_key}")),
            dismissed.into_any_element(),
            self.composer_mode_popup.closing_since(),
        )
        .into_any_element()
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = BezelTheme::of(cx).clone();
        let cfg = self.agent_config(cx);
        let surface = self.surface_config.clone();
        let palette = resolve_agent_surface_palette(&surface, &bt);
        if self.restoring {
            return div().size_full().bg(palette.root_bg).track_focus(&self.focus_handle)
                .flex().items_center().justify_center().text_size(px(13.0))
                .text_color(bt.text_muted).child("Opening conversation…").into_any_element();
        }
        let pane_alpha = cx.try_global::<AppThemeState>().map_or(1.0, |state| {
            agent_pane_alpha(
                bt.vibrancy,
                state.settings.window_opacity,
                surface.backdrop_tint,
            )
        });
        let glass = pane_alpha < 1.0;
        // Reuse the last wakeup snapshot for elapsed ticks, scrolling and composer redraws.
        let mut snap = self.render_snapshot.take().unwrap_or_else(|| {
            let snap = self.runner.snapshot();
            self.find.refresh(&snap.items, cx);
            snap
        });
        let raw_window = (snap.token_usage.context_window, snap.context_window);
        let is_running = self.launch.borrow().is_some() || matches!(snap.status, AgentRunStatus::Running);
        let is_pi = self.is_pi_family();
        let pane_key = self.pane_key();
        let now_ms = now_unix_ms();

        let measured_width = self.pane_width_px.get();
        let pane_width_px = if measured_width > 1.0 {
            measured_width
        } else {
            f32::from(window.viewport_size().width)
        };
        let overlay_drawers = pane_width_px < AGENT_DRAWER_OVERLAY_WIDTH_PX;
        let side_drawers_w = inline_drawer_width(overlay_drawers, self.config_drawer_open);
        let column_width = (pane_width_px - side_drawers_w).max(0.0);
        let pane_height_px = match self.pane_height_px.get() {
            h if h > 1.0 => h,
            _ => f32::from(window.viewport_size().height),
        };
        // Running turns need room for both Steer and Follow-up.
        let compact_composer =
            column_width < AGENT_COMPACT_COMPOSER_WIDTH_PX || (is_running && column_width < 760.0);
        let narrow = column_width < 460.0;
        let short = pane_height_px < 500.0;

        let pane_width_cell = Rc::clone(&self.pane_width_px);
        let pane_height_cell = Rc::clone(&self.pane_height_px);
        let width_tracker = canvas(
            move |bounds, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w > 1.0 && h > 1.0 && (pane_width_cell.get() != w || pane_height_cell.get() != h)
                {
                    pane_width_cell.set(w);
                    pane_height_cell.set(h);
                    window.request_animation_frame();
                }
            },
            |_bounds, _, _window, _cx| {},
        )
        .size_full()
        .absolute()
        .top_0()
        .left_0();

        let cwd_basename = self
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| shorten_home(&self.cwd));

        let effective_provider = self.effective_provider().to_owned();
        let effective_thinking = self.effective_thinking_level(&cfg);
        let active_model_id = chat_model_id(self.chat_model.as_ref(), &snap).to_owned();
        let brand = if effective_provider.is_empty() {
            &active_model_id
        } else {
            &effective_provider
        };
        let backend = self.backend;
        let model_icon = |size: f32, fallback: Hsla| {
            if surface.segments.show_provider_icon && !brand.is_empty() {
                render_provider_brand_icon(brand, size, provider_accent_color(brand, &bt))
            } else {
                bicons::icon(backend_glyph(backend))
                    .size(px(size))
                    .flex_none()
                    .text_color(fallback)
                    .into_any_element()
            }
        };

        let thread_title = if snap.items.is_empty() {
            "New conversation".to_string()
        } else {
            auto_title_from_items(&snap.items)
        };

        let col_max_w = surface.transcript_width.max_width_px();
        let floating = surface.composer_shape == AgentComposerShape::FloatingPill;
        let dock_max_w = composer_max_width(&surface);
        let warm_canvas = !glass && bt.appearance.is_dark()
            && (surface.dark_surface_theme.eq_ignore_ascii_case("titanium")
                || surface.dark_surface_theme.eq_ignore_ascii_case("charcoal"));
        let hover_bg = bt.element_hover;
        let header_runtime_showing = self.header_runtime_popup.get().is_some();
        let mode_pop_showing = self.composer_mode_popup.get().is_some();

        let selected_model = self.available_models.iter().position(|m| {
            m.id.eq_ignore_ascii_case(&active_model_id)
                && (effective_provider.is_empty() || m.provider.eq_ignore_ascii_case(&effective_provider))
        });
        // Before the first usage frame, resolve the same window for the meter and breakdown.
        if is_pi && (self.model_override_active
            || (snap.token_usage.context_window == 0 && snap.context_window.unwrap_or(0) == 0))
        {
            snap.token_usage.context_window = 0;
            snap.context_window = selected_model
                .map(|idx| self.available_models[idx].context_window)
                .filter(|w| *w > 0);
        }
        // Compute context window metrics early so TopBar reactive line & composer both share them
        let ctx_used = context_tokens_used(&snap);
        let ctx_window = term_core::pi_runtime::effective_context_window(&snap, &cfg.pi, &active_model_id);
        let ctx_ratio = (ctx_used as f64 / ctx_window as f64).min(1.0) as f32;
        let ctx_pct = ((ctx_ratio as f64) * 100.0).clamp(0.0, 100.0).round() as u32;
        let warn_threshold = cfg.pi.compaction_trigger(ctx_window)
            .map_or(95, |trigger| (trigger.saturating_mul(100).div_ceil(ctx_window) as u32).min(95));
        let danger_threshold = (warn_threshold + 12).min(95);
        let positive_tone: Hsla = if surface.color_blind_mode {
            gpui::rgb(0x38bdf8).into()
        } else {
            bt.success
        };
        let ctx_color = if ctx_pct >= danger_threshold {
            bt.danger
        } else if ctx_pct >= warn_threshold {
            bt.warning
        } else {
            bt.text_muted
        };
        let ctx_dot_color = if ctx_pct >= danger_threshold {
            bt.danger
        } else if ctx_pct >= warn_threshold {
            bt.warning
        } else if surface.session_accent {
            bt.accent
        } else {
            positive_tone.opacity(0.85)
        };
        let ctx_window_upper = compact_window_num_upper(ctx_window);
        let ctx_used_upper = compact_window_num_upper(ctx_used);
        let compact_label = cfg.pi.compaction_trigger_label(ctx_window);
        let ctx_tooltip = format!(
            "Context: {ctx_used_upper} / {ctx_window_upper} ({ctx_pct}%)\nAuto-compaction: {}",
            compact_label.as_deref().unwrap_or("off")
        );

        let top_reactive_line: Option<AnyElement> =
            (surface.context_reactive_line == AgentContextLineMode::TopBar).then(|| {
                let fill_ratio = ctx_ratio.clamp(0.02, 1.0);
                div()
                    .w_full()
                    .h(px(2.0))
                    .flex_none()
                    .bg(palette.border_subtle)
                    .overflow_hidden()
                    .child(div().h_full().w(gpui::relative(fill_ratio)).bg(ctx_dot_color))
                    .into_any_element()
            });

        let active_transport = self.effective_transport(&cfg);
        let runtime_badge_label = format!(
            "{} · {}",
            self.backend.short_label(),
            active_transport.short_badge()
        );
        let cli_terminal_tooltip = format!("Open {} CLI in Terminal", self.backend.short_label());

        // Shared deduplicated header utility icons: Terminal CLI, History, Search, Customize, Settings, New Thread
        let make_utility_cluster = |cx: &mut Context<Self>| {
            let cli_tip = cli_terminal_tooltip.clone();
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_none()
                .child(
                    ghost_icon_btn(
                        ("agent-top-terminal-cli", pane_key),
                        glyph::Terminal,
                        false,
                        &bt,
                    )
                    .tooltip(move |window, cx| Tooltip::text(cli_tip.clone(), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.launch_cli_in_terminal(cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    ghost_icon_btn(
                        ("agent-top-history", pane_key),
                        glyph::Clock,
                        self.history_open,
                        &bt,
                    )
                    .tooltip(|window, cx| Tooltip::text("History (⌃R)", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_history(Some(window), cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    ghost_icon_btn(
                        ("agent-top-find", pane_key),
                        glyph::Search,
                        self.find.open,
                        &bt,
                    )
                    .tooltip(|window, cx| Tooltip::with_keystroke("Find", "⌘F", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_transcript_find(window, cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    ghost_icon_btn(
                        ("agent-top-customize", pane_key),
                        glyph::Palette,
                        self.customize_drawer_open,
                        &bt,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::text("Customize Agent Surface (/customize)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_customize_drawer(cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    ghost_icon_btn(("agent-top-settings", pane_key), glyph::Settings2, false, &bt)
                        .tooltip(|window, cx| {
                            Tooltip::text("Coding Agent settings (/settings)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings(PiSettingsCategory::default(), cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    ghost_icon_btn(
                        ("agent-top-new", pane_key),
                        glyph::MessageSquarePlus,
                        false,
                        &bt,
                    )
                    .tooltip(|window, cx| Tooltip::text("New chat in a separate tab (/new)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_chat(None, cx);
                        cx.stop_propagation();
                    })),
                )
        };

        // ── 1. Configurable Header (`Minimal` | `Standard` | `Hidden`) ────
        let show_mode_in_header = surface.header_style == AgentHeaderStyle::Standard
            && !compact_composer
            && !surface.segments.show_permission_badge;

        let standard_top_bar: Option<AnyElement> =
            (surface.header_style == AgentHeaderStyle::Standard).then(|| {
                let utility_cluster = make_utility_cluster(cx);
                div()
                    .h(px(TOP_BAR_H))
                    .w_full()
                    .px(px(14.0))
                    .flex_none()
                    .when(!glass, |el| el.bg(palette.header_bg))
                    .border_b_1()
                    .border_color(palette.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .flex_1()
                            .child(model_icon(
                                14.0,
                                if surface.session_accent { bt.accent } else { bt.text_muted },
                            ))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .min_w_0()
                                    .child(thread_title),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .child(popover::trigger_press(
                                        div()
                                            .id(("agent-top-runtime", pane_key))
                                            .h(px(22.0))
                                            .px(px(7.0))
                                            .rounded(px(6.0))
                                            .bg(if self.header_runtime_popup.is_open() {
                                                bt.element_active
                                            } else {
                                                palette.card_bg
                                            })
                                            .border_1()
                                            .border_color(palette.border_subtle)
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .when(!self.header_runtime_popup.is_open(), |el| {
                                                el.hover(move |s| s.bg(hover_bg))
                                            })
                                            .tooltip(|window, cx| {
                                                Tooltip::text(
                                                    "Switch agent runtime or CLI/ACP transport",
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                if this.header_runtime_popup.take_press_was_open() {
                                                    popover::close_popup(this, cx, |v| {
                                                        &mut v.header_runtime_popup
                                                    });
                                                } else {
                                                    this.close_all_popups(cx);
                                                    this.header_runtime_popup.open(());
                                                }
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .font_family(bt.font_mono.clone())
                                                    .text_size(px(11.0))
                                                    .text_color(bt.text_muted)
                                                    .child(runtime_badge_label.clone()),
                                            )
                                            .child(
                                                bicons::icon(glyph::ChevronDown)
                                                    .size(px(10.0))
                                                    .text_color(bt.text_faint),
                                            ),
                                        |v| &mut v.header_runtime_popup,
                                        cx,
                                    ))
                                    .when(header_runtime_showing, |el| {
                                        let card = self.render_backend_popover_card(
                                            "agent-top-rt",
                                            pane_key,
                                            &bt,
                                            |v| &mut v.header_runtime_popup,
                                            cx,
                                        );
                                        el.child(popover::anchored_menu_below(
                                            SharedString::from(format!(
                                                "agent-top-rt-pop-{pane_key}"
                                            )),
                                            card.into_any_element(),
                                            self.header_runtime_popup.closing_since(),
                                        ))
                                    }),
                            )
                            .when(show_mode_in_header, |el| {
                                el.child(
                                    div()
                                        .relative()
                                        .flex_none()
                                        .child(popover::trigger_press(
                                            composer_pill(
                                                ("agent-pill-mode", pane_key),
                                                self.composer_mode_popup.is_open(),
                                                &bt,
                                            )
                                            .tooltip(|window, cx| {
                                                Tooltip::with_keystroke(
                                                    "Permission mode",
                                                    "⇧Tab",
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                if this.composer_mode_popup.take_press_was_open() {
                                                    popover::close_popup(this, cx, |v| {
                                                        &mut v.composer_mode_popup
                                                    });
                                                } else {
                                                    this.close_all_popups(cx);
                                                    this.composer_mode_popup.open(());
                                                }
                                                cx.notify();
                                            }))
                                            .child(status_dot(mode_dot_color(self.mode, &bt)))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(bt.text_faint)
                                                    .child(self.mode.label()),
                                            ),
                                            |v| &mut v.composer_mode_popup,
                                            cx,
                                        ))
                                        .when(mode_pop_showing, |el| {
                                            el.child(self.render_mode_popover(pane_key, &bt, cx))
                                        }),
                                )
                            }),
                    )
                    .child(utility_cluster)
                    .into_any_element()
            });

        // Subtle floating top utility cluster & runtime crumb for `Minimal` (Tern default)
        let minimal_floating_chrome: Option<AnyElement> =
            (surface.header_style == AgentHeaderStyle::Minimal).then(|| {
                let utility_cluster = make_utility_cluster(cx);
                let branch_hint = self.git_branch.clone();
                div()
                    .absolute()
                    .top(px(8.0))
                    .left(px(12.0))
                    .right(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(popover::trigger_press(
                                div()
                                    .id(("agent-min-runtime", pane_key))
                                    .h(px(24.0))
                                    .px(px(7.5))
                                    .rounded(px(7.0))
                                    .bg(if self.header_runtime_popup.is_open() {
                                        bt.element_active
                                    } else {
                                        palette.root_bg.opacity(0.94)
                                    })
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .cursor_pointer()
                                    .when(!self.header_runtime_popup.is_open(), |el| {
                                        el.hover(move |s| s.bg(hover_bg))
                                    })
                                    .tooltip(|window, cx| {
                                        Tooltip::text(
                                            "Switch agent runtime or CLI/ACP transport",
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.header_runtime_popup.take_press_was_open() {
                                            popover::close_popup(this, cx, |v| {
                                                &mut v.header_runtime_popup
                                            });
                                        } else {
                                            this.close_all_popups(cx);
                                            this.header_runtime_popup.open(());
                                        }
                                        cx.notify();
                                    }))
                                    .child(model_icon(
                                        12.0,
                                        if surface.session_accent { bt.accent } else { bt.text_faint },
                                    ))
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(bt.text_muted)
                                            .child(runtime_badge_label.clone()),
                                    )
                                    .when_some(
                                        branch_hint.filter(|_| !compact_composer && !snap.items.is_empty()),
                                        |el, branch| {
                                            el.child(
                                                div()
                                                    .font_family(bt.font_mono.clone())
                                                    .text_size(px(10.5))
                                                    .text_color(bt.text_faint.opacity(0.75))
                                                    .max_w(px(110.0))
                                                    .truncate()
                                                    .child(format!("· {branch}")),
                                            )
                                        },
                                    ),
                                |v| &mut v.header_runtime_popup,
                                cx,
                            ))
                            .when(header_runtime_showing, |el| {
                                let card = self.render_backend_popover_card(
                                    "agent-min-rt",
                                    pane_key,
                                    &bt,
                                    |v| &mut v.header_runtime_popup,
                                    cx,
                                );
                                el.child(popover::anchored_menu_below(
                                    SharedString::from(format!("agent-min-rt-pop-{pane_key}")),
                                    card.into_any_element(),
                                    self.header_runtime_popup.closing_since(),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .px(px(3.0))
                            .py(px(2.0))
                            .rounded(px(8.0))
                            .bg(palette.root_bg.opacity(0.94))
                            .border_1()
                            .border_color(palette.border_subtle)
                            .child(utility_cluster),
                    )
                    .into_any_element()
            });

        // ── 2. Find Bar (ONLY when open) ──────────────────────────────────
        let active_find_idx = self.find.active_match_idx;
        let active_find_id = self.find.matches.get(active_find_idx).copied();
        let inline_find_bar: Option<AnyElement> = self.find.open.then(|| {
            let query = self.find.input.read(cx).value().to_owned();
            render_inline_find_bar(
                &self.find.input,
                &query,
                active_find_idx,
                self.find.matches.len(),
                col_max_w,
                &palette,
                pane_key,
                &bt,
                cx,
            )
        });

        // ── 3. Transcript or Centered Editorial Empty State ───────────────
        let effective_thinking_vis =
            effective_thinking_visibility_for_surface(self.backend, &cfg, &surface);
        let auto_fold = effective_auto_fold_tools(&cfg, &surface);

        let last_idx = snap.items.len().saturating_sub(1);
        let last_assistant_idx = snap
            .items
            .iter()
            .enumerate()
            .rposition(|(idx, item)| {
                matches!(item, TranscriptItem::AssistantText { .. })
                    && !should_skip_empty_assistant_item(item, is_running && idx == last_idx)
            });

        let hide_tool_activity = surface.tool_display_mode == AgentToolDisplayMode::Hidden;
        let is_compact_density = surface.density == AgentLayoutDensity::Compact;
        let quiet_empty = is_pi
            && (cfg.pi.quiet_startup != PiQuietStartup::Off
                || !cfg.pi.interaction.show_startup_splash);
        let effective_hero = if (quiet_empty || short)
            && matches!(
                surface.empty_hero_style,
                AgentEmptyHeroStyle::TernBrand | AgentEmptyHeroStyle::Suggestions
            ) {
            AgentEmptyHeroStyle::Minimal
        } else {
            surface.empty_hero_style
        };

        let transcript_px = match surface.density {
            _ if narrow => 12.0,
            AgentLayoutDensity::Compact => 12.0,
            AgentLayoutDensity::Balanced => 24.0,
            AgentLayoutDensity::Comfortable => 28.0,
        };
        let dock_px = match surface.density {
            _ if narrow => 12.0,
            AgentLayoutDensity::Compact => 12.0,
            AgentLayoutDensity::Balanced => 20.0,
            AgentLayoutDensity::Comfortable => 24.0,
        };

        let pending_permissions: Vec<&AgentPermissionPrompt> = snap
            .active_permissions
            .iter()
            .filter(|p| p.resolved.is_none())
            .collect();
        let awaiting_approval = !pending_permissions.is_empty();
        let is_minimal_status = surface.status_line_preset == AgentStatusLinePreset::Minimal;
        let is_compact_status = surface.status_line_preset == AgentStatusLinePreset::Compact;
        let is_detailed_status = surface.status_line_preset == AgentStatusLinePreset::Detailed;
        let is_powerline_status = surface.status_line_preset == AgentStatusLinePreset::Powerline;

        let show_resolved_badge = cfg.pi.appearance.show_resolved_model_badge && !is_minimal_status;
        let show_ctx_meter_segment = cfg.show_context_hud
            && surface.segments.show_context_meter
            && surface.context_reactive_line != AgentContextLineMode::Off;
        let inline_meter = uses_inline_meter(
            &surface,
            !short && !narrow,
            show_ctx_meter_segment && ctx_used > 0,
        );
        let show_micro_strip = !inline_meter
            && (is_detailed_status || is_powerline_status || show_resolved_badge);
        let live_worker = surface.subagent_live_preview
            && snap.subagents.iter().any(|w| w.status == ToolCallStatus::Running);
        // Keep one activity readout, and never imply work continues during approval.
        let show_activity = is_running && !awaiting_approval && !live_worker;
        let show_activity_strip = show_activity && !show_micro_strip;

        let active_inspected_worker = self.inspected_worker_id.as_deref().and_then(|id| snap.find_worker(id));
        let resolved_inspected_worker_id = active_inspected_worker.map(|worker| worker.id.as_str());

        let transcript_area: AnyElement = if let Some(worker) = active_inspected_worker {
            self.rendered_item_child_indices.borrow_mut().clear();
            render_worker_inspector_view(
                worker,
                compact_composer,
                &cfg,
                &surface,
                &palette,
                self.backend,
                auto_fold,
                self.all_tools_expanded,
                &self.expanded_fold_groups,
                &self.worker_item_toggles,
                effective_thinking_vis,
                &self.artifact_cache,
                &self.artifact_source_view,
                &self.cwd,
                col_max_w,
                transcript_px,
                pane_key,
                self.copied_item_key,
                now_ms,
                &self.worker_scroll_handle,
                &bt,
                cx,
            )
        } else if snap.items.is_empty() && snap.subagents.is_empty() {
            render_editorial_empty_state(
                self.backend,
                &cwd_basename,
                self.git_branch.as_deref(),
                effective_hero,
                &palette,
                pane_key,
                &bt,
                cx,
            )
        } else {
            let render_entries = group_transcript_entries_with_surface(
                &snap,
                auto_fold,
                self.all_tools_expanded,
                &self.expanded_fold_groups,
                effective_thinking_vis,
                surface.group_file_reads,
                surface.tool_display_mode,
            );
            let total_entries = render_entries.len();
            let prompt_anchors = collect_prompt_rail_anchors(&render_entries, &snap.items);
            let window_start = self.transcript_window.start_for(&render_entries, &snap.items);
            self.preload_visible_artifacts(&snap, &render_entries[window_start..], cx);
            let hidden_entry_count = window_start;
            let find_match_set = &self.find.match_ids;

            let mut item_nodes: Vec<AnyElement> =
                Vec::with_capacity(total_entries.saturating_sub(window_start) + 3);
            let mut prev_row_kind: Option<TranscriptRowKind> = None;
            let mut child_index_map = self.rendered_item_child_indices.borrow_mut();
            child_index_map.clear();

            if hidden_entry_count > 0 {
                let load_more_count = hidden_entry_count.min(TRANSCRIPT_WINDOW_STEP);
                item_nodes.push(
                    div()
                        .w_full()
                        .when_some(col_max_w, |d, w| d.max_w(px(w)))
                        .mb(px(12.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(9.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.border_subtle)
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
                                    bicons::icon(glyph::Clock)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(bt.text_faint),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.text_muted)
                                        .truncate()
                                        .child(format!(
                                            "{hidden_entry_count} earlier {} collapsed for speed",
                                            if hidden_entry_count == 1 {
                                                "item"
                                            } else {
                                                "items"
                                            }
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(("agent-load-earlier-step", pane_key))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(bt.element_active)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.transcript_window.auto_follow = false;
                                            this.transcript_window.start = this
                                                .transcript_window
                                                .start
                                                .saturating_sub(TRANSCRIPT_WINDOW_STEP);
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(format!("Load +{load_more_count}")),
                                )
                                .child(
                                    div()
                                        .id(("agent-load-earlier-all", pane_key))
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.transcript_window.auto_follow = false;
                                            this.transcript_window.start = 0;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child("Show all"),
                                ),
                        )
                        .into_any_element(),
                );
            }

            for entry in render_entries.into_iter().skip(window_start) {
                let row_kind = match &entry {
                    TranscriptRenderEntry::GroupedFileReads { .. }
                    | TranscriptRenderEntry::FoldedToolRun { .. } => TranscriptRowKind::Tool,
                    TranscriptRenderEntry::Single(idx) => match snap.items.get(*idx) {
                        Some(TranscriptItem::UserPrompt { .. }) => TranscriptRowKind::UserPrompt,
                        Some(TranscriptItem::ToolCall { .. }) => TranscriptRowKind::Tool,
                        _ => TranscriptRowKind::ProseOrOther,
                    },
                };
                let item_id = match &entry {
                    TranscriptRenderEntry::Single(idx) => Some(snap.items[*idx].id()),
                    _ => None,
                };

                let node: Option<AnyElement> = match entry {
                    TranscriptRenderEntry::Single(idx) => snap.items.get(idx).and_then(|item| {
                        if hide_tool_activity && matches!(item, TranscriptItem::ToolCall { .. }) {
                            return None;
                        }
                        let is_tail_streaming = is_running && idx == last_idx;
                        if should_skip_empty_assistant_item(item, is_tail_streaming) {
                            return None;
                        }
                        let item_id = item.id();
                        let is_last_assistant = last_assistant_idx == Some(idx);
                        let flags = TranscriptItemFlags {
                            is_streaming: is_tail_streaming,
                            is_search_match: find_match_set.contains(&item_id),
                            is_active_search_match: active_find_id == Some(item_id),
                            is_last_assistant,
                        };
                        Some(render_transcript_item(
                            item,
                            &snap,
                            &cfg,
                            &surface,
                            &palette,
                            self.backend,
                            pane_key,
                            flags,
                            self.copied_item_key,
                            &self.artifact_cache,
                            &self.artifact_source_view,
                            &self.cwd,
                            now_ms,
                            &bt,
                            cx,
                        ))
                    }),
                    TranscriptRenderEntry::GroupedFileReads {
                        group_key,
                        indices,
                        total_duration_ms,
                        expanded,
                    } => (!hide_tool_activity).then(|| {
                        if expanded {
                            let children: Vec<AnyElement> = indices
                                .iter()
                                .filter_map(|&idx| {
                                    let item = snap.items.get(idx)?;
                                    let item_id = item.id();
                                    let flags = TranscriptItemFlags {
                                        is_streaming: is_running && idx == last_idx,
                                        is_search_match: find_match_set.contains(&item_id),
                                        is_active_search_match: active_find_id == Some(item_id),
                                        is_last_assistant: last_assistant_idx == Some(idx),
                                    };
                                    Some(render_transcript_item(
                                        item,
                                        &snap,
                                        &cfg,
                                        &surface,
                                        &palette,
                                        self.backend,
                                        pane_key,
                                        flags,
                                        self.copied_item_key,
                                        &self.artifact_cache,
                                        &self.artifact_source_view,
                                        &self.cwd,
                                        now_ms,
                                        &bt,
                                        cx,
                                    ))
                                })
                                .collect();
                            render_expanded_read_group_with_children(
                                group_key,
                                indices.len(),
                                total_duration_ms,
                                children,
                                &palette,
                                pane_key,
                                &bt,
                                cx,
                            )
                        } else {
                            render_grouped_file_reads_row(
                                group_key,
                                &indices,
                                &snap,
                                total_duration_ms,
                                &surface,
                                &palette,
                                pane_key,
                                &bt,
                                cx,
                            )
                        }
                    }),
                    TranscriptRenderEntry::FoldedToolRun {
                        group_key,
                        indices,
                        category_counts,
                        total_duration_ms,
                        expanded,
                    } => (!hide_tool_activity).then(|| {
                        let header = render_folded_tool_run_row(
                            group_key,
                            indices.len(),
                            &category_counts,
                            total_duration_ms,
                            expanded,
                            &surface,
                            pane_key,
                            &bt,
                            cx,
                        );
                        if !expanded {
                            header
                        } else {
                            let children: Vec<AnyElement> = indices
                                .iter()
                                .filter_map(|&idx| {
                                    let item = snap.items.get(idx)?;
                                    let item_id = item.id();
                                    let flags = TranscriptItemFlags {
                                        is_streaming: is_running && idx == last_idx,
                                        is_search_match: find_match_set.contains(&item_id),
                                        is_active_search_match: active_find_id == Some(item_id),
                                        is_last_assistant: last_assistant_idx == Some(idx),
                                    };
                                    Some(render_transcript_item(
                                        item,
                                        &snap,
                                        &cfg,
                                        &surface,
                                        &palette,
                                        self.backend,
                                        pane_key,
                                        flags,
                                        self.copied_item_key,
                                        &self.artifact_cache,
                                        &self.artifact_source_view,
                                        &self.cwd,
                                        now_ms,
                                        &bt,
                                        cx,
                                    ))
                                })
                                .collect();
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(header)
                                .child(
                                    div()
                                        .w_full()
                                        .pl(px(14.0))
                                        .ml(px(9.0))
                                        .border_l_1()
                                        .border_color(palette.border_subtle)
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .children(children),
                                )
                                .into_any_element()
                        }
                    }),
                };

                if let Some(el) = node {
                    if let Some(id) = item_id {
                        child_index_map.insert(id, item_nodes.len());
                    }
                    let top_gap = prev_row_kind
                        .map(|prev| transcript_row_gap_px(prev, row_kind, surface.density))
                        .unwrap_or(0.0);
                    item_nodes.push(
                        div()
                            .w_full()
                            .when_some(col_max_w, |d, w| d.max_w(px(w)))
                            .when(top_gap > 0.5, |d| d.mt(px(top_gap)))
                            .child(el)
                            .into_any_element(),
                    );
                    prev_row_kind = Some(row_kind);
                }
            }

            if let Some(pending_id) = self.transcript_window.pending_scroll_item_id.take()
                && let Some(&child_idx) = child_index_map.get(&pending_id)
            {
                self.scroll_handle.scroll_to_item(child_idx);
            }
            drop(child_index_map);

            // Whisper-quiet streaming indicator when agent is working without a spinning tool/thinking tail
            let tail_already_spinning = snap.items.last().is_some_and(|item| {
                matches!(
                    item,
                    TranscriptItem::Thinking { .. }
                        | TranscriptItem::ToolCall {
                            status: ToolCallStatus::Running,
                            ..
                        }
                )
            });
            if show_activity && show_micro_strip && !tail_already_spinning {
                let elapsed_label = snap
                    .run_started_ms
                    .map(|start| format_duration_ms(now_ms.saturating_sub(start)));
                let activity = snap
                    .last_activity_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Working…");
                let tail_mt = prev_row_kind
                    .map(|prev| {
                        transcript_row_gap_px(prev, TranscriptRowKind::ProseOrOther, surface.density)
                    })
                    .unwrap_or(0.0);
                item_nodes.push(
                    div()
                        .w_full()
                        .when_some(col_max_w, |d, w| d.max_w(px(w)))
                        .when(tail_mt > 0.5, |d| d.mt(px(tail_mt)))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .child(transcript_running_dot(
                            format!("agent-working-spin-{pane_key}"),
                            surface.motion,
                            &bt,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(transcript_secondary(&bt))
                                .child(activity.to_string()),
                        )
                        .when_some(elapsed_label, |el, dur| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child(dur),
                            )
                        })
                        .into_any_element(),
                );
            }

            let top_pad = match surface.header_style {
                AgentHeaderStyle::Minimal => 50.0,
                AgentHeaderStyle::Standard => if is_compact_density { 12.0 } else { 20.0 },
                AgentHeaderStyle::Hidden => if is_compact_density { 12.0 } else { 22.0 },
            };
            let bottom_pad = if short || is_compact_density { 16.0 } else { 26.0 };

            let scroll_content = div()
                .id(("agent-transcript-scroll", pane_key))
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .px(px(transcript_px))
                .pt(px(top_pad))
                .pb(px(bottom_pad))
                .children(item_nodes);

            let prompt_rail = (prompt_anchors.len() >= 2).then(|| {
                render_transcript_prompt_rail(
                    &prompt_anchors,
                    self.transcript_window.active_rail_prompt_id,
                    top_pad + 8.0,
                    bottom_pad + 34.0,
                    pane_key,
                    &bt,
                    cx,
                )
            });

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .on_scroll(cx.listener(Self::handle_transcript_scroll_wheel))
                .child(
                    scroll::Viewport::new(
                        format!("agent-transcript-vp-{pane_key}"),
                        scroll_content,
                        Axis::Vertical,
                    )
                    .fill()
                    .track_scroll(&self.scroll_handle),
                )
                .when_some(prompt_rail, |el, rail| el.child(rail))
                .when(!self.transcript_window.auto_follow, |el| {
                    el.child(
                        div()
                            .id(("agent-jump-latest", pane_key))
                            .absolute()
                            .bottom(px(34.0))
                            .right(px(20.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded_full()
                            .bg(bt.surface_overlay)
                            .border_1()
                            .border_color(bt.border)
                            .shadow(content_shadows())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.jump_to_latest();
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::ArrowDown)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child("Latest"),
                            ),
                    )
                })
                .into_any_element()
        };

        // ── 4. Contextual Overlays Above Composer (ONLY when active) ──────
        let permission_cards = awaiting_approval.then(|| {
            render_permission_gate_cards(&pending_permissions, pane_key, &bt, cx)
        });

        let pending_pi_ui: Vec<&PiExtensionUiRequest> = snap
            .pi_ui_requests
            .iter()
            .filter(|r| r.resolved.is_none() && !self.dismissed_pi_ui_ids.contains(&r.id))
            .collect();
        let pi_ui_input_focused = self
            .pi_ui_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let pi_ui_has_text = !self.pi_ui_input.read(cx).value().trim().is_empty();
        let pi_ui_cards = (!pending_pi_ui.is_empty()).then(|| {
            render_pi_extension_ui_cards(
                &pending_pi_ui,
                &self.pi_ui_input,
                pi_ui_input_focused,
                pi_ui_has_text,
                self.pi_ui_select_index,
                pane_key,
                &bt,
                cx,
            )
        });

        let pi_retry_pill = snap
            .pi_retry
            .as_ref()
            .map(|retry| render_pi_retry_pill(retry, &bt));

        let pi_compaction_pill = snap.pi_compaction.as_ref().and_then(|comp| {
            let sig = pi_compaction_signature(comp);
            if !comp.active && self.dismissed_compaction_sig.as_deref() == Some(sig.as_str()) {
                return None;
            }
            Some(render_pi_compaction_pill(
                comp,
                sig,
                surface.motion,
                pane_key,
                &bt,
                cx,
            ))
        });

        let pi_queue_strip = if let Some(launch) = self.launch.borrow().as_ref() {
            Some(div().text_sm().text_color(bt.text_muted).truncate()
                .child(format!("Starting Emu · {} pending · {}", launch.inputs.len() + 1,
                    truncate_single_line_preview(&launch.prompt, 80))).into_any_element())
        } else {
            (!snap.pi_queued.is_empty()).then(|| render_pi_queue_strip(&snap.pi_queued, cfg.pi.steering_mode, &bt))
        };

        let show_plan_panel = cfg.show_plan_widget && !snap.plan_steps.is_empty();
        let todo_pop_showing = show_plan_panel && self.composer_todo_popup.get().is_some();
        let todo_popover_w = todo_popover_width(
            pane_width_px,
            side_drawers_w,
            dock_px,
            dock_max_w.unwrap_or(COLUMN_MAX_W),
        );
        let composer_todo_button = show_plan_panel.then(|| {
            render_composer_todo_button(
                &snap.plan_steps,
                self.composer_todo_popup.is_open(),
                todo_pop_showing,
                self.composer_todo_popup.closing_since(),
                TaskLayout::new(todo_popover_w, pane_height_px, show_activity_strip && short),
                &palette,
                pane_key,
                &bt,
                cx,
            )
        });

        let checkpoint_bar = self
            .checkpoint_summary
            .as_ref()
            .map(|summary| render_checkpoint_bar(summary, pane_key, &bt, cx));

        let handoff_banner = self
            .pending_handoff
            .map(|(from_b, to_b)| render_handoff_banner(from_b, to_b, pane_key, &bt, cx));

        let notice_strip = if let Some(err) = self.error_banner.as_ref() {
            Some(render_inline_notice(
                NoticeTone::Danger,
                err,
                pane_key,
                true,
                &bt,
                cx,
            ))
        } else {
            self.checkpoint_notice.as_ref().map(|(tone, msg)| {
                render_inline_notice(*tone, msg, pane_key, false, &bt, cx)
            })
        };

        let recap_is_editorial_footer = surface.header_style != AgentHeaderStyle::Standard;
        let recap_card = self.recap_open.then(|| {
            let recap = build_thread_recap(&snap.items);
            render_recap_card(
                &recap,
                self.recap_copied,
                recap_is_editorial_footer,
                col_max_w,
                &palette,
                pane_key,
                &bt,
                cx,
            )
        });
        let (recap_top, recap_footer) = if recap_is_editorial_footer {
            (None, recap_card)
        } else {
            (recap_card, None)
        };

        // ── 5. Frameless Single-Surface Composer & Unified Status Line ────
        let completions = self.active_completions(cx);
        let completion_popover = (!completions.is_empty()).then(|| {
            let sel = self
                .completion_selected_idx
                .min(completions.len().saturating_sub(1));
            // Page instead of dropping commands past the visible row limit.
            let limit = self.agent_config(cx).pi.interaction.autocomplete_items.clamp(3, 20) as usize;
            let start = sel / limit * limit;
            let end = (start + limit).min(completions.len());
            render_completion_popover(&completions[start..end], sel - start, pane_key, &bt, cx)
        });

        let composer_focused = self
            .composer_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let composer_has_text = !self.composer_input.read(cx).value().trim().is_empty();
        let composer_can_send = composer_has_text || !self.pending_attachments.is_empty();

        let model_chip_label = selected_model
            .map(|idx| &self.available_models[idx])
            .map(|m| {
                let name = m.display_name.trim();
                if name.is_empty() {
                    m.id.clone()
                } else {
                    name.to_string()
                }
            })
            .or_else(|| {
                find_pi_model_catalog_entry(&active_model_id)
                    .map(|entry| entry.display_name.to_string())
            })
            .unwrap_or_else(|| {
                if is_pi && active_model_id.trim().is_empty() {
                    "Auto".to_string()
                } else {
                    truncate_preview_chars(&active_model_id, 26)
                }
            });
        let cwd_short = shorten_home(&self.cwd);
        let session_cost = effective_cost_usd(&snap);
        let session_cost_usd = session_cost.unwrap_or(0.0);
        let subagent_cost_usd = snap.total_subagent_cost_usd();
        let subagent_count = snap.subagents.iter().filter(|w| w.kind == AgentWorkerKind::Subagent).count();
        let (main_cost_label, subagent_cost_label) =
            format_composer_cost_parts(session_cost_usd, subagent_cost_usd);
        let cost_pill_tooltip =
            format_cost_pill_tooltip(session_cost_usd, subagent_cost_usd, subagent_count);

        let is_dark = bt.appearance.is_dark();
        let accent_fg = contrast_on(bt.accent);

        let status_sep = if surface.status_line_preset == AgentStatusLinePreset::Powerline {
            "▶"
        } else {
            pi_status_separator_glyph(&surface.status_line_separator, &cfg.pi.appearance.symbol_preset)
        };
        let gen_rate_label = if surface.segments.show_generation_rate {
            let elapsed_s = snap
                .effective_turn_duration_ms(now_ms)
                .map(|ms| (ms as f64 / 1000.0).max(0.2))
                .unwrap_or(1.0);
            let out_tok = snap.token_usage.output_tokens;
            let tps = if out_tok > 0 {
                (out_tok as f64 / elapsed_s).clamp(1.0, 999.0)
            } else {
                0.0
            };
            Some(if tps > 0.5 {
                format!("{tps:.0} tok/s")
            } else {
                "0 tok/s".to_string()
            })
        } else {
            None
        };

        let show_window_label = show_ctx_meter_segment && !is_minimal_status && !is_compact_status;
        let show_hidden_customize_btn = surface.header_style == AgentHeaderStyle::Hidden;

        let inline_gen_rate_label = (!show_micro_strip && !compact_composer)
            .then(|| gen_rate_label.clone())
            .flatten();

        let micro_telemetry_strip: Option<AnyElement> = show_micro_strip.then(|| {
            let tip = ctx_tooltip.clone();
            let strip_h = if is_compact_status || is_minimal_status {
                18.0
            } else {
                22.0
            };
            let mut left_items = div().flex().items_center().gap(px(5.0)).min_w_0();
            let mut has_left = false;

            if show_ctx_meter_segment {
                has_left = true;
                let mut ctx_btn = div()
                    .id(("agent-ctx-micro", pane_key))
                    .h(px(18.0))
                    .px(px(if is_powerline_status { 7.0 } else { 5.0 }))
                    .rounded(px(if is_powerline_status { 4.0 } else { 5.0 }))
                    .when(is_powerline_status, |el| el.bg(palette.card_bg))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_context_modal(cx);
                        cx.stop_propagation();
                    }))
                    .child(status_dot(ctx_dot_color))
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ctx_color)
                            .child(format!("{ctx_pct}%")),
                    );
                if is_powerline_status {
                    ctx_btn = ctx_btn.border_1().border_color(palette.border_subtle);
                }
                left_items = left_items.child(ctx_btn);
            }

            if let Some(rate) = gen_rate_label {
                if has_left && !status_sep.trim().is_empty() {
                    left_items = left_items.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child(status_sep),
                    );
                }
                has_left = true;
                left_items = left_items.child(
                    div()
                        .when(is_powerline_status, |el| {
                            el.px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(palette.card_bg)
                                .border_1()
                                .border_color(palette.border_subtle)
                        })
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(positive_tone)
                        .child(rate),
                );
            }

            if is_detailed_status {
                if has_left && !status_sep.trim().is_empty() {
                    left_items = left_items.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child(status_sep),
                    );
                }
                left_items = left_items.child(
                    div()
                        .when(is_powerline_status, |el| {
                            el.px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(palette.card_bg)
                        })
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .truncate()
                        .child(format!(
                            "{} {} {} {} steer:{}",
                            effective_provider,
                            status_sep,
                            self.mode.label().to_ascii_lowercase(),
                            status_sep,
                            cfg.pi.steering_mode.label()
                        )),
                );
            }

            div()
                .w_full()
                .px(px(if surface.transparent_status_line { 6.0 } else { 8.0 }))
                .h(px(strip_h))
                .rounded(px(6.0))
                .when(!surface.transparent_status_line && !is_minimal_status, |el| {
                    el.bg(palette.card_bg.opacity(0.60))
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(left_items)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(show_window_label, |el| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(ctx_window_upper.clone()),
                            )
                        })
                        .when(show_resolved_badge, |el| {
                            el.child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(palette.accent_tint)
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.accent)
                                    .child(active_model_id.clone()),
                            )
                        }),
                )
                .into_any_element()
        });

        let effort_col = effort_accent_color(effective_thinking, &bt);
        let effort_streaming_active = is_running && surface.motion != AgentMotionMode::Off;

        let inline_context = !show_micro_strip && show_ctx_meter_segment && ctx_used > 0;
        let meter_details = (inline_meter && (is_detailed_status || show_resolved_badge)).then(|| {
            let mut parts = Vec::new();
            if is_detailed_status {
                parts.push(effective_provider.to_string());
                parts.push(self.mode.label().to_ascii_lowercase());
                parts.push(format!("steer: {}", cfg.pi.steering_mode.label()));
            }
            if show_resolved_badge {
                parts.push(active_model_id.to_string());
            }
            parts.join(&format!(" {status_sep} "))
        });
        let compact_context = inline_context && column_width < 360.0 && !short;
        let running_activity_strip = show_activity_strip.then(|| {
            let elapsed_ms = snap
                .run_started_ms
                .map(|start| now_ms.saturating_sub(start))
                .unwrap_or(0);
            let elapsed_str = format_elapsed_clock_ms(elapsed_ms);
            let activity_label = snap
                .last_activity_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Working…")
                .to_string();
            let muted_col = transcript_secondary(&bt);
            let step_col = if is_dark { gpui::rgb(0xbbb7b0).into() } else { bt.text_muted };
            let dots_el = cfg.show_avatars_and_orb.then(|| {
                transcript_running_dot(format!("running-strip-{pane_key}"), surface.motion, &bt)
            });

            div()
                .min_w_0()
                .px(px(6.0))
                .py(px(3.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w_0()
                        .flex_1()
                        .children(dots_el)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(12.0))
                                        .text_color(muted_col)
                                        .child(elapsed_str),
                                )
                                .when(compact_context, |row| {
                                    row.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(muted_col)
                                            .child(format!("{ctx_pct}%")),
                                    )
                                }),
                        )
                        .child(div().w(px(1.0)).h(px(11.0)).bg(palette.border_subtle).flex_none())
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(step_col)
                                .truncate()
                                .min_w_0()
                                .child(activity_label),
                        ),
                )
                .into_any_element()
        });

        let hook_status_bar: Option<AnyElement> = surface.segments.show_hook_status.then(|| {
            let ext_count = self.pi_resources.extensions.len();
            let skill_count = self.pi_resources.skills.len();
            let threshold = compact_label
                .map_or_else(|| "off".to_string(), |label| format!("@{label}"));
            let hooks = if ext_count > 0 || skill_count > 0 {
                format!("hooks {status_sep} {ext_count} ext {status_sep} {skill_count} skills")
            } else {
                "hooks ready".to_string()
            };
            let hook_summary = format!("{status_sep} {hooks} {status_sep} auto-compact {threshold}");
            div()
                .w_full()
                .px(px(10.0))
                .pt(px(2.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.0))
                        .text_color(bt.text_faint)
                        .child(hook_summary),
                )
                .into_any_element()
        });

        let show_composer_ctx_ring = inline_context && column_width >= 360.0;
        let inline_ctx_tip = match meter_details {
            Some(details) => format!("{ctx_tooltip}\n{details}"),
            None => ctx_tooltip,
        };
        let quiet_cost_col = bt.text_muted;
        let idle_send_bg: Hsla = if is_dark {
            gpui::rgb(0x262830).into()
        } else {
            bt.element_active
        };
        let idle_send_fg: Hsla = if is_dark {
            gpui::rgb(0x666b78).into()
        } else {
            bt.text_faint
        };
        let active_send_bg: Hsla = if is_dark {
            gpui::rgb(0xe6e9ef).into()
        } else {
            bt.accent
        };
        let active_send_fg: Hsla = if is_dark {
            gpui::rgb(0x18191e).into()
        } else {
            accent_fg
        };
        let stop_circle_bg: Hsla = if is_dark {
            gpui::rgb(0xe6e9ef).into()
        } else {
            bt.text
        };
        let stop_square_fg: Hsla = if is_dark {
            gpui::rgb(0x18191e).into()
        } else {
            bt.bg
        };

        let right_actions = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none()
            .when_some(inline_gen_rate_label, |el, rate| {
                el.child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(positive_tone)
                        .child(rate),
                )
            })
            .when(show_composer_ctx_ring, |el| {
                let ring_tone = context_ring_tone_bucket(ctx_ratio);
                let inline_ctx_text_col = match ring_tone {
                    ContextMeterTone::Critical => bt.danger,
                    ContextMeterTone::Warning => bt.warning,
                    ContextMeterTone::Healthy => quiet_cost_col,
                };
                let ring_el = render_context_usage_ring(
                    ctx_ratio,
                    palette.border_subtle,
                    surface.color_blind_mode,
                    &bt,
                );
                el.child(
                    div()
                        .id(("agent-ctx-inline", pane_key))
                        .h(px(24.0))
                        .px(px(5.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .when(self.context_modal_open, |d| d.bg(bt.element_active))
                        .when(!self.context_modal_open, |d| {
                            d.hover(move |s| s.bg(hover_bg))
                        })
                        .tooltip(move |window, cx| {
                            Tooltip::text(inline_ctx_tip.clone(), window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_context_modal(cx);
                            cx.stop_propagation();
                        }))
                        .child(ring_el)
                        .when(ctx_used > 0 && !compact_composer, |d| {
                            d.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(inline_ctx_text_col)
                                    .child(format!("{ctx_pct}%")),
                            )
                        }),
                )
            })
            .when(
                surface.segments.show_cost_pill
                    && !narrow
                    && (session_cost.is_some() || subagent_cost_usd > 0.0),
                |el| {
                    let tooltip_text = cost_pill_tooltip.clone();
                    let sub_cost_color = if subagent_cost_usd > 0.0 {
                        quiet_cost_col
                    } else {
                        bt.text_faint.opacity(0.85)
                    };
                    el.child(
                        div()
                            .id(("agent-usage-cost-pill", pane_key))
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(5.5))
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .cursor_pointer()
                            .when(self.usage_modal_open, |el| el.bg(bt.element_active))
                            .when(!self.usage_modal_open, |el| {
                                el.hover(move |s| s.bg(hover_bg))
                            })
                            .tooltip(move |window, cx| {
                                Tooltip::text(tooltip_text.clone(), window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_usage_modal(cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(quiet_cost_col)
                                    .child(if compact_composer && subagent_cost_usd > 0.0 {
                                        format_worker_cost_compact(
                                            session_cost_usd + subagent_cost_usd,
                                        )
                                    } else {
                                        main_cost_label
                                    }),
                            )
                            .when(subagent_cost_usd > 0.0 && !compact_composer, |d| {
                                d.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(sub_cost_color)
                                        .child(subagent_cost_label),
                                )
                            }),
                    )
                },
            )
            .when(show_hidden_customize_btn, |el| {
                el.child(
                    div()
                        .id(("agent-hidden-customize", pane_key))
                        .size(px(26.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(self.customize_drawer_open, |b| b.bg(bt.element_active))
                        .when(!self.customize_drawer_open, |b| {
                            b.hover(move |s| s.bg(hover_bg))
                        })
                        .tooltip(|window, cx| {
                            Tooltip::text("Customize Agent Surface (/customize)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_customize_drawer(cx);
                            cx.stop_propagation();
                        }))
                        .child(bicons::icon(glyph::Palette).size(px(13.0)).text_color(
                            if self.customize_drawer_open {
                                bt.accent
                            } else {
                                bt.text_muted
                            },
                        )),
                )
            })
            .child(
                div()
                    .id(("agent-attach-image-btn", pane_key))
                    .size(px(26.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| {
                        Tooltip::text("Attach screenshot or image (/attach)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_image_attachment_picker(cx);
                        cx.stop_propagation();
                    }))
                    .child(bicons::icon(glyph::Paperclip).size(px(13.0)).text_color(
                        if !self.pending_attachments.is_empty() {
                            bt.accent
                        } else {
                            bt.text_muted
                        },
                    )),
            )
            .when(
                is_running && is_pi && !compact_composer && composer_can_send,
                |el| {
                    el.child(
                        div()
                            .id(("agent-pi-followup-btn", pane_key))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::with_keystroke(
                                    "Queue follow-up after turn",
                                    "⌥↵",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_pi_follow_up(Some(window), cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(bt.text_muted)
                                    .child("Follow-up"),
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.text_faint)
                                    .child("⌥↵"),
                            ),
                    )
                    .child(
                        div()
                            .id(("agent-pi-steer-btn", pane_key))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(if composer_can_send {
                                bt.element_active
                            } else {
                                palette.card_bg
                            })
                            .border_1()
                            .border_color(palette.border_subtle)
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::with_keystroke("Steer active turn", "↵", window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_composer(Some(window), cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child("Steer"),
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.text_faint)
                                    .child("↵"),
                            ),
                    )
                },
            )
            .when(is_running && compact_composer && composer_can_send, |el| {
                el.child(
                    ghost_icon_btn(
                        ("agent-steer-compact", pane_key),
                        glyph::ArrowUp,
                        false,
                        &bt,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::with_keystroke("Steer active turn", "↵", window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_composer(Some(window), cx);
                        cx.stop_propagation();
                    })),
                )
            })
            .when(is_running, |el| {
                el.child(
                    div()
                        .id(("agent-stop-btn", pane_key))
                        .size(px(if floating && !narrow { 32.0 } else { 26.0 }))
                        .rounded_full()
                        .bg(stop_circle_bg)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.88))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(|window, cx| Tooltip::text("Stop turn (Esc)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stop_active_run(cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div().size(px(11.0)).rounded(px(2.5)).bg(stop_square_fg),
                        ),
                )
            })
            .when(!is_running, |el| {
                el.child(
                    div()
                        .id(("agent-send-btn", pane_key))
                        .size(px(if floating && !narrow { 32.0 } else { 26.0 }))
                        .rounded_full()
                        .bg(if composer_can_send {
                            active_send_bg
                        } else {
                            idle_send_bg
                        })
                        .when(composer_can_send, |b| {
                            b.cursor_pointer().hover(|s| s.opacity(0.9))
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(move |window, cx| {
                            if composer_can_send {
                                Tooltip::with_keystroke("Send", "↵", window, cx)
                            } else {
                                Tooltip::text("Write a message or attach a file to send", window, cx)
                            }
                        })
                        .when(composer_can_send, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| {
                                this.submit_composer(Some(window), cx);
                                cx.stop_propagation();
                            }))
                        })
                        .child(bicons::icon(glyph::ArrowUp).size(px(13.0)).text_color(
                            if composer_can_send {
                                active_send_fg
                            } else {
                                idle_send_fg
                            },
                        )),
                )
            });

        // Build anchored Tern Model Picker Popover when active & configured
        let use_anchored_model_popover = self.model_picker_open
            && fits_anchored_picker(column_width, pane_height_px)
            && surface.model_picker_style == AgentModelPickerStyle::AnchoredPopover
            && surface.segments.show_model_pill;
        let anchored_model_popover: Option<AnyElement> = use_anchored_model_popover.then(|| {
            let query = self.model_picker_search_input.read(cx).value().to_string();
            let weak_filter = cx.entity().downgrade();
            let weak_model = cx.entity().downgrade();
            let weak_think = cx.entity().downgrade();
            let weak_close = cx.entity().downgrade();
            render_anchored_model_picker_popover(
                pane_key,
                self.model_picker_search_input.clone(),
                &query,
                &self.available_models,
                self.models_loading,
                self.models_live_discovered,
                self.model_picker_provider_filter.as_deref(),
                self.pi_model_picker_selected,
                &active_model_id,
                &effective_provider,
                effective_thinking,
                &bt,
                move |provider, _window, cx| {
                    let _ = weak_filter.update(cx, |this, cx| {
                        this.model_picker_provider_filter = provider;
                        this.pi_model_picker_selected = 0;
                        cx.notify();
                    });
                },
                move |model_id, provider, window, cx| {
                    let _ = weak_model.update(cx, |this, cx| {
                        this.apply_selected_model(provider, model_id, cx);
                        this.model_picker_open = false;
                        this.focus_composer(window, cx);
                    });
                },
                move |level, _window, cx| {
                    let _ = weak_think.update(cx, |this, cx| {
                        if this.effective_thinking_level(&this.agent_config(cx)) != level {
                            this.mutate_pi_settings(|pi| pi.default_thinking_level = level, cx);
                            this.set_effort(effort_for_pi_thinking(level), cx);
                        }
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.refresh_available_models(cx);
                    cx.stop_propagation();
                }),
                move |window, cx| {
                    let _ = weak_close.update(cx, |this, cx| {
                        this.model_picker_open = false;
                        this.focus_composer(window, cx);
                        cx.notify();
                    });
                },
            )
        });

        let model_label_col = bt.text;
        let cwd_col = transcript_secondary(&bt);
        let branch_col = if surface.color_blind_mode {
            gpui::rgb(0x38bdf8).into()
        } else {
            cwd_col
        };
        let has_leading_selector = surface.segments.show_model_pill
            || (surface.segments.show_permission_badge && !compact_composer);

        let left_selectors = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .flex_1()
            .when(surface.segments.show_model_pill, |el| {
                el.child(
                    div()
                        .relative()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .child(
                            div()
                                .id(("agent-model-role-chip", pane_key))
                                .min_w_0()
                                .rounded_full()
                                .border_1()
                                .border_color(if self.model_picker_open { bt.accent } else { bt.border })
                                .px(px(if narrow { 6.0 } else { 10.0 }))
                                .py(px(5.0))
                                .when(self.model_picker_open, |b| b.bg(bt.element_active))
                                .flex()
                                .items_center()
                                .gap(px(5.5))
                                .cursor_pointer()
                                .when(!self.model_picker_open, |el| {
                                    el.hover(move |s| s.bg(hover_bg))
                                })
                                .tooltip(|window, cx| {
                                    Tooltip::text(
                                        "Model, role & thinking level (/model)",
                                        window,
                                        cx,
                                    )
                                })
                                .capture_any_mouse_down(cx.listener(
                                    |this, ev: &gpui::MouseDownEvent, _, _| {
                                        if ev.button == MouseButton::Left {
                                            this.model_picker_was_open_on_down =
                                                this.model_picker_open;
                                        }
                                    },
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let was_open = this.model_picker_was_open_on_down;
                                    this.model_picker_was_open_on_down = false;
                                    if was_open {
                                        this.model_picker_open = false;
                                        this.focus_composer(window, cx);
                                        cx.notify();
                                    } else {
                                        this.toggle_model_picker(Some(window), cx);
                                    }
                                    cx.stop_propagation();
                                }))
                                .when(surface.segments.show_provider_icon, |btn| {
                                    btn.child(model_icon(13.0, bt.accent))
                                })
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(model_label_col)
                                        .min_w_0().max_w(px(if narrow { 112.0 } else { 180.0 }))
                                        .truncate()
                                        .child(model_chip_label),
                                )
                                .when(
                                    surface.segments.show_thinking_badge
                                        && !compact_composer
                                        && effective_thinking != PiThinkingLevel::Off,
                                    |el| {
                                        let (badge_icon, badge_tone): (&'static [u8], Hsla) =
                                            match effective_thinking {
                                                PiThinkingLevel::Max => (
                                                    glyph::Flame,
                                                    gpui::rgb(if is_dark {
                                                        0xfb7185
                                                    } else {
                                                        0xe11d48
                                                    })
                                                    .into(),
                                                ),
                                                PiThinkingLevel::High | PiThinkingLevel::XHigh => (
                                                    glyph::Flame,
                                                    gpui::rgb(if is_dark {
                                                        0xf59e0b
                                                    } else {
                                                        0xd97706
                                                    })
                                                    .into(),
                                                ),
                                                PiThinkingLevel::Medium => (
                                                    glyph::Sparkles,
                                                    bt.accent.opacity(0.88),
                                                ),
                                                PiThinkingLevel::Minimal
                                                | PiThinkingLevel::Low
                                                | PiThinkingLevel::Off => {
                                                    (glyph::Brain, bt.text_muted)
                                                }
                                            };
                                        let show_label = !cfg.pi.appearance.compact_thinking_level
                                            || is_detailed_status;
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.5))
                                                .child(
                                                    bicons::icon(badge_icon)
                                                        .size(px(10.5))
                                                        .text_color(badge_tone),
                                                )
                                                .when(show_label, |b| {
                                                    b.child(
                                                        div()
                                                            .font_family(bt.font_mono.clone())
                                                            .text_size(px(10.0))
                                                            .text_color(badge_tone)
                                                            .child(pi_thinking_short_label(
                                                                effective_thinking,
                                                            )),
                                                    )
                                                }),
                                        )
                                    },
                                )
                                .child(
                                    bicons::icon(glyph::ChevronDown)
                                        .size(px(10.5))
                                        .text_color(cwd_col),
                                ),
                        )
                        .when_some(anchored_model_popover, |el, pop| el.child(pop)),
                )
            })
            .when(surface.segments.show_permission_badge && !compact_composer, |el| {
                el.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(popover::trigger_press(
                            composer_pill(
                                ("agent-pill-mode", pane_key),
                                self.composer_mode_popup.is_open(),
                                &bt,
                            )
                            .tooltip(|window, cx| {
                                Tooltip::with_keystroke("Permission mode", "⇧Tab", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if this.composer_mode_popup.take_press_was_open() {
                                    popover::close_popup(this, cx, |v| {
                                        &mut v.composer_mode_popup
                                    });
                                } else {
                                    this.close_all_popups(cx);
                                    this.composer_mode_popup.open(());
                                }
                                cx.notify();
                            }))
                            .child(status_dot(mode_dot_color(self.mode, &bt)))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child(self.mode.label()),
                            ),
                            |v| &mut v.composer_mode_popup,
                            cx,
                        ))
                        .when(mode_pop_showing, |el| {
                            el.child(self.render_mode_popover(pane_key, &bt, cx))
                        }),
                )
            })
            .when(
                !compact_composer
                    && column_width >= 680.0
                    && (surface.segments.show_cwd || surface.segments.show_git_branch),
                |el| {
                    el.when(has_leading_selector, |row| {
                        row.child(
                            div()
                                .w(px(1.0))
                                .h(px(12.0))
                                .flex_none()
                                .bg(palette.border_subtle),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .when(surface.segments.show_cwd, |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.5))
                                        .min_w_0()
                                        .child(
                                            bicons::icon(glyph::Folder)
                                                .size(px(12.0))
                                                .flex_none()
                                                .text_color(cwd_col),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(cwd_col)
                                                .max_w(px(170.0))
                                                .truncate()
                                                .child(cwd_short.clone()),
                                        ),
                                )
                            })
                            .when(surface.segments.show_git_branch, |row| {
                                row.when_some(self.git_branch.as_ref(), |inner, branch| {
                                    inner.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.5))
                                            .flex_none()
                                            .child(
                                                bicons::icon(glyph::GitBranch)
                                                    .size(px(11.0))
                                                    .text_color(branch_col),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(branch_col)
                                                    .max_w(px(110.0))
                                                    .truncate()
                                                    .child(branch.clone()),
                                            ),
                                    )
                                })
                            }),
                    )
                },
            );

        let (
            composer_radius,
            composer_px,
            composer_pt,
            composer_pb,
            use_shadow,
            composer_bg_col,
            composer_border,
        ) = match surface.composer_shape {
            AgentComposerShape::FloatingPill => (
                if narrow { 18.0 } else { 24.0 },
                12.0,
                14.0,
                10.0,
                true,
                if warm_canvas {
                    palette.composer_bg.blend(gpui::rgba(0x242320bb).into())
                } else {
                    palette.composer_bg
                },
                if composer_focused && surface.session_accent {
                    bt.accent.opacity(0.32)
                } else if composer_focused {
                    bt.border_strong
                } else {
                    palette.border_subtle
                },
            ),
            AgentComposerShape::StatusBand => (
                16.0,
                16.0,
                11.0,
                9.0,
                false,
                palette.composer_bg,
                if composer_focused {
                    bt.accent.opacity(0.40)
                } else {
                    palette.border_subtle
                },
            ),
            AgentComposerShape::MinimalBar => (
                10.0,
                12.0,
                7.0,
                7.0,
                false,
                palette.card_bg,
                if composer_focused {
                    bt.accent.opacity(0.45)
                } else {
                    palette.border_subtle
                },
            ),
            AgentComposerShape::BorderedBox => (
                8.0,
                14.0,
                10.0,
                9.0,
                false,
                palette.composer_bg,
                if composer_focused {
                    bt.accent.opacity(0.55)
                } else {
                    bt.border_strong
                },
            ),
        };

        let composer_border = if !floating && !composer_focused && effort_streaming_active {
            effort_col.opacity(0.45)
        } else {
            composer_border
        };

        let embedded_reactive_line: Option<AnyElement> = (surface.context_reactive_line
            == AgentContextLineMode::Embedded
            && !surface.segments.show_context_meter
            && ctx_ratio > 0.01)
            .then(|| {
                let fill_ratio = ctx_ratio.clamp(0.01, 1.0);
                let inset_x = composer_radius * 0.45;
                div()
                    .absolute()
                    .top_0()
                    .left(px(inset_x))
                    .right(px(inset_x))
                    .h(px(1.5))
                    .rounded_t(px(composer_radius))
                    .bg(palette.border_subtle.opacity(0.4))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(fill_ratio))
                            .bg(ctx_dot_color.opacity(0.75)),
                    )
                    .into_any_element()
            });

        let pending_attachments_strip: Option<AnyElement> =
            (!self.pending_attachments.is_empty()).then(|| {
                let remove_bg = bt.bg.opacity(0.92);
                let remove_border = palette.border_subtle;
                let remove_fg = bt.text;
                let remove_hover_bg = bt.danger;
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .pb(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(format!(
                                "{}/{MAX_PENDING_IMAGE_ATTACHMENTS} images",
                                self.pending_attachments.len()
                            )),
                    )
                    .children(self.pending_attachments.iter().enumerate().map(|(idx, att)| {
                        let path_for_img = att.path.clone();
                        let path_for_rm = att.path.clone();
                        let tip_label = format!(
                            "{} ({})",
                            att.file_name,
                            format_attachment_size(att.byte_len)
                        );
                        let card_key = pane_key.wrapping_mul(31).wrapping_add(idx as u64);
                        div()
                            .id(("agent-pending-att", card_key))
                            .relative()
                            .size(px(56.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(palette.border_subtle)
                            .bg(palette.card_bg)
                            .tooltip(move |window, cx| Tooltip::text(tip_label.clone(), window, cx))
                            .child(
                                img(path_for_img)
                                    .size(px(56.0))
                                    .rounded(px(7.0))
                                    .object_fit(ObjectFit::Cover),
                            )
                            .child(
                                div()
                                    .id(("agent-pending-att-rm", card_key))
                                    .absolute()
                                    .top(px(-5.0))
                                    .right(px(-5.0))
                                    .size(px(16.0))
                                    .rounded_full()
                                    .bg(remove_bg)
                                    .border_1()
                                    .border_color(remove_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(remove_hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_pending_attachment(&path_for_rm, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(9.0))
                                            .text_color(remove_fg),
                                    ),
                            )
                    }))
                    .into_any_element()
            });

        let draft_trimmed = self.composer_input.read(cx).value();
        let draft_trimmed = draft_trimmed.trim_start();
        let bang_mode_banner: Option<AnyElement> = draft_trimmed.starts_with('!').then(|| {
            let is_double = draft_trimmed.starts_with("!!");
            div()
                .pb(px(5.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(bt.warning.opacity(0.16))
                        .border_1()
                        .border_color(bt.warning.opacity(0.45))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.warning)
                        .child(if is_double { "!! bash" } else { "! bash" }),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(bt.text_muted)
                        .child(if is_double {
                            "Runs shell command without adding output to Emu context"
                        } else {
                            "Runs shell command & includes output in Emu's next turn"
                        }),
                )
                .into_any_element()
        });
        let composer_border = if draft_trimmed.starts_with('!') {
            bt.warning.opacity(0.65)
        } else {
            composer_border
        };

        let composer_inner = div()
            .w_full()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(Self::handle_composer_capture_key_down))
            .when_some(bang_mode_banner, |el, banner| el.child(banner))
            .when_some(pending_attachments_strip, |el, strip| el.child(strip))
            .child(div().w_full().min_w_0().px(px(5.0)).child(self.composer_input.clone()))
            .child(
                div()
                    .pt(px(if surface.composer_shape == AgentComposerShape::MinimalBar {
                        5.0
                    } else {
                        8.0
                    }))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(left_selectors)
                    .child(right_actions),
            );

        let composer_px = if narrow { 10.0 } else { composer_px };
        let composer_card = div()
            .relative()
            .w_full()
            .when(!surface.transparent_status_line, |el| el.bg(composer_bg_col))
            .when(surface.transparent_status_line, |el| {
                el.bg(composer_bg_col.opacity(0.45))
            })
            .rounded(px(composer_radius))
            .border_1()
            .border_color(composer_border)
            .when(use_shadow, |el| el.shadow(content_shadows()))
            .px(px(composer_px))
            .pt(px(composer_pt))
            .pb(px(composer_pb))
            .flex()
            .flex_col()
            .when_some(embedded_reactive_line, |el, line| el.child(line))
            .child(composer_inner);

        let dock_bottom_pb = match surface.composer_shape {
            _ if narrow || short => 8.0,
            AgentComposerShape::FloatingPill => 22.0,
            AgentComposerShape::StatusBand => 10.0,
            _ if is_compact_density => 10.0,
            _ => 16.0,
        };

        let composer_overlays = div()
            .w_full()
            .min_w_0()
            .when_some(dock_max_w, |d, w| d.max_w(px(w)))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when_some(notice_strip, |el, strip| el.child(strip))
            .when_some(handoff_banner, |el, banner| el.child(banner))
            .when_some(permission_cards, |el, cards| el.child(cards))
            .when_some(pi_ui_cards, |el, cards| el.child(cards))
            .when_some(pi_retry_pill, |el, pill| el.child(pill))
            .when_some(pi_compaction_pill, |el, pill| el.child(pill))
            .when_some(pi_queue_strip, |el, strip| el.child(strip))
            .when_some(checkpoint_bar, |el, bar| el.child(bar))
            .when_some(completion_popover, |el, pop| el.child(pop));

        let parent_model_for_dock = snap.active_model.as_deref().or(snap.model_name.as_deref());
        let docked_worker_switcher: Option<AnyElement> =
            (!snap.subagents.is_empty() && surface.subagent_live_preview && !awaiting_approval)
                .then(|| {
                    let workers = &snap.subagents;
                    let live = workers.iter().any(|w| w.status == ToolCallStatus::Running);
                    let inspecting = active_inspected_worker.is_some();
                    let history = !live || inspecting || self.worker_history;
                    let collapsed = self
                        .worker_dock_collapsed
                        .unwrap_or(!live || short || inspecting);
                    let mut dock = div().w_full().flex().flex_col().gap(px(4.0)).child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(("worker-summary", pane_key))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .py(px(4.0))
                                    .cursor_pointer()
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(bt.element_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.worker_dock_collapsed = Some(!collapsed);
                                        cx.notify();
                                    }))
                                    .child(
                                        bicons::icon(if collapsed {
                                            glyph::ChevronRight
                                        } else {
                                            glyph::ChevronDown
                                        })
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .text_color(bt.text_muted)
                                            .child(if inspecting {
                                                format!("Switch worker ({})", workers.len())
                                            } else {
                                                worker_summary(workers)
                                            }),
                                    ),
                            )
                            .when(live && !inspecting, |d| {
                                d.child(
                                    div()
                                        .id(("worker-history", pane_key))
                                        .text_size(px(11.5))
                                        .text_color(bt.text_muted)
                                        .rounded(px(5.0))
                                        .px(px(6.0))
                                        .py(px(4.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bt.element_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.worker_history = !history;
                                            this.worker_dock_collapsed = Some(false);
                                            cx.notify();
                                        }))
                                        .child(if history {
                                            "Show live".to_string()
                                        } else {
                                            format!("All ({})", workers.len())
                                        }),
                                )
                            }),
                    );
                    if !collapsed {
                        dock = dock.child(if compact_composer || short {
                            let rows = if history {
                                workers.iter().collect()
                            } else {
                                select_wait_batch_workers(workers)
                            };
                            render_compact_workers(
                                &rows,
                                resolved_inspected_worker_id,
                                pane_key,
                                now_ms,
                                &bt,
                                cx,
                            )
                        } else if history {
                            render_docked_worker_switcher(
                                workers,
                                resolved_inspected_worker_id,
                                parent_model_for_dock,
                                &palette,
                                pane_key,
                                now_ms,
                                &self.worker_dock_scroll_handle,
                                &bt,
                                cx,
                            )
                        } else {
                            render_live_workers(
                                &select_wait_batch_workers(workers),
                                &surface,
                                &palette,
                                pane_key,
                                now_ms,
                                &self.worker_bento_scroll_handle,
                                &bt,
                                cx,
                            )
                        });
                    }
                    dock.into_any_element()
                });

        let stack_status = narrow && !short && show_plan_panel && show_activity_strip;
        let share_status = running_activity_strip.is_some() && !stack_status;
        let composer_dock = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .when(warm_canvas, |dock| {
                dock.bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(palette.root_bg.opacity(0.0), 0.0),
                    gpui::linear_color_stop(gpui::rgba(0x312e29a0), 1.0),
                ))
            })
            .px(px(dock_px))
            .pt(px(4.0))
            .pb(px(dock_bottom_pb))
            .gap(px(4.0))
            .child(composer_overlays)
            .child(
                div()
                    .w_full()
                    .when_some(dock_max_w, |inner, w| inner.max_w(px(w)))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .when(running_activity_strip.is_some() || composer_todo_button.is_some(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .px(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(stack_status, |row| row.flex_col().items_start())
                                .when_some(running_activity_strip, |row, strip| {
                                    row.child(
                                        div().min_w_0()
                                            .when(stack_status, |d| d.w_full())
                                            .when(!stack_status, |d| d.flex_1())
                                            .child(strip),
                                    )
                                })
                                .when_some(composer_todo_button, |row, button| {
                                    row.child(
                                        div().ml_auto().min_w_0().max_w_full()
                                            .when(share_status, |d| d.max_w(gpui::relative(0.5)))
                                            .child(button),
                                    )
                                }),
                        )
                    })
                    .when_some(micro_telemetry_strip, |el, strip| {
                        el.child(div().w_full().child(strip))
                    })
                    .when_some(docked_worker_switcher, |el, switcher| {
                        el.child(div().w_full().child(switcher))
                    })
                    .child(composer_card)
                    .when_some(hook_status_bar, |el, bar| el.child(bar)),
            );

        // History overlays the pane without changing transcript width or scroll geometry.
        let history = self.history_open.then(|| self.render_history(pane_key, &bt, cx));
        let config_drawer = self.config_drawer_open.then(|| {
            render_config_drawer(self, &cfg, pane_key, overlay_drawers, &bt, cx)
        });

        let transcript_bottom_fade: Option<AnyElement> =
            (!glass && !warm_canvas && active_inspected_worker.is_none() && !snap.items.is_empty())
                .then(|| render_transcript_bottom_fade(palette.root_bg));

        let transcript_slot = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .when(cfg.pi.appearance.mouse_click_to_focus, |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.focus_active_input_or_composer(window, cx);
                    }),
                )
            })
            .child(transcript_area)
            .when_some(transcript_bottom_fade, |el, fade| el.child(fade))
            .when(active_inspected_worker.is_none(), |el| {
                el.when_some(minimal_floating_chrome, |inner, chrome| inner.child(chrome))
            });

        let main_column = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .when_some(inline_find_bar, |el, bar| el.child(bar))
            .when_some(recap_top, |el, card| el.child(card))
            .child(transcript_slot)
            .when_some(recap_footer, |el, footer| el.child(footer))
            .child(composer_dock);

        // Assemble body with either side-by-side or overlay drawers
        let body = if overlay_drawers {
            let has_overlay = config_drawer.is_some();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(main_column)
                .when(has_overlay, |el| {
                    el.child(
                        div()
                            .id(("agent-drawer-scrim", pane_key))
                            .absolute()
                            .inset_0()
                            .bg(bt.scrim())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.config_drawer_open = false;
                                cx.notify();
                                cx.stop_propagation();
                            })),
                    )
                })
                .when_some(config_drawer, |el, drawer| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .w(px(310.0))
                            .max_w(px(340.0))
                            .shadow(frame_shadows())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(drawer),
                    )
                })
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_row()
                .child(main_column)
                .when_some(config_drawer, |el, drawer| el.child(drawer))
        };

        // ── 7. Live Customize Surface Drawer & Native Modals ──────────────
        let customize_drawer: Option<AnyElement> = self.customize_drawer_open.then(|| {
            let weak_mut = cx.entity().downgrade();
            render_agent_customize_drawer(
                pane_key,
                &surface,
                &bt,
                move |mutate, _window, cx| {
                    let _ = weak_mut.update(cx, |this, cx| {
                        this.mutate_agent_surface(mutate, cx);
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.open_settings(PiSettingsCategory::Appearance, cx);
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, window, cx| {
                    this.customize_drawer_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
        });

        let context_modal: Option<AnyElement> = self.context_modal_open.then(|| {
            let breakdown = compute_context_breakdown(&snap, &cfg.pi, &active_model_id);
            render_context_breakdown_modal(
                pane_key,
                &breakdown,
                &bt,
                cx.listener(|this, _, window, cx| {
                    this.context_modal_open = false;
                    this.execute_prompt_or_command("/compact".to_string(), Some(window), cx);
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, window, cx| {
                    this.context_modal_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
        });

        let model_picker_modal: Option<AnyElement> =
            (self.model_picker_open && !use_anchored_model_popover).then(|| {
                let query = self.model_picker_search_input.read(cx).value().to_string();
                let weak_filter = cx.entity().downgrade();
                let weak_model = cx.entity().downgrade();
                let weak_think = cx.entity().downgrade();
                render_model_role_picker(
                    pane_key,
                    self.model_picker_search_input.clone(),
                    &query,
                    &self.available_models,
                    self.models_loading,
                    self.models_live_discovered,
                    self.model_picker_provider_filter.as_deref(),
                    self.pi_model_picker_selected,
                    &active_model_id,
                    &effective_provider,
                    effective_thinking,
                    &bt,
                    move |provider, _window, cx| {
                        let _ = weak_filter.update(cx, |this, cx| {
                            this.model_picker_provider_filter = provider;
                            this.pi_model_picker_selected = 0;
                            cx.notify();
                        });
                    },
                    move |model_id, provider, window, cx| {
                        let _ = weak_model.update(cx, |this, cx| {
                            this.apply_selected_model(provider, model_id, cx);
                            this.model_picker_open = false;
                            this.focus_composer(window, cx);
                        });
                    },
                    move |level, _window, cx| {
                        let _ = weak_think.update(cx, |this, cx| {
                            if this.effective_thinking_level(&this.agent_config(cx)) != level {
                                this.mutate_pi_settings(|pi| pi.default_thinking_level = level, cx);
                                this.set_effort(effort_for_pi_thinking(level), cx);
                            }
                        });
                    },
                    cx.listener(|this, _, _, cx| {
                        this.refresh_available_models(cx);
                        cx.stop_propagation();
                    }),
                    cx.listener(|this, _, window, cx| {
                        this.model_picker_open = false;
                        this.focus_composer(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
            });

        let provider_picker_modal: Option<AnyElement> = self.provider_picker_open.then(|| {
            let query = self.provider_picker_search_input.read(cx).value().to_string();
            let summaries = summarize_pi_providers(
                &self.available_models,
                self.models_live_discovered,
                &effective_provider,
            );
            let weak_pick = cx.entity().downgrade();
            render_provider_picker_modal(
                pane_key,
                self.provider_picker_search_input.clone(),
                &query,
                &summaries,
                self.models_loading,
                self.pi_provider_picker_selected,
                &bt,
                move |provider_id, preferred_model, window, cx| {
                    let _ = weak_pick.update(cx, |this, cx| {
                        this.select_provider_with_model(provider_id, preferred_model, cx);
                        this.provider_picker_open = false;
                        this.focus_composer(window, cx);
                        cx.notify();
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.refresh_available_models(cx);
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, window, cx| {
                    this.provider_picker_open = false;
                    this.toggle_model_picker(Some(window), cx);
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, _, cx| {
                    this.open_settings(PiSettingsCategory::Providers, cx);
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, window, cx| {
                    this.provider_picker_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
        });

        let usage_modal: Option<AnyElement> = self.usage_modal_open.then(|| {
            let report = compute_usage_report(&self.history_entries, &snap, now_ms);
            let updated_label = format_updated_ago(now_ms.saturating_sub(self.usage_updated_ms));
            let weak_tab = cx.entity().downgrade();
            render_usage_analytics_modal(
                pane_key,
                &report,
                self.usage_details_tab,
                &updated_label,
                &bt,
                move |details_tab, _window, cx| {
                    let _ = weak_tab.update(cx, |this, cx| {
                        this.usage_details_tab = details_tab;
                        cx.notify();
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.usage_updated_ms = now_unix_ms();
                    this.refresh_history_entries();
                    cx.notify();
                    cx.stop_propagation();
                }),
                cx.listener(|this, _, window, cx| {
                    this.usage_modal_open = false;
                    this.focus_composer(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
        });

        let drop_accent = bt.accent;
        (snap.token_usage.context_window, snap.context_window) = raw_window;
        self.render_snapshot = Some(snap);
        div()
            .id(("agent-view-root", pane_key))
            .relative()
            .size_full()
            .bg(palette.root_bg.opacity(pane_alpha))
            .when(warm_canvas, |root| {
                root.bg(gpui::linear_gradient(
                    120.0,
                    gpui::linear_color_stop(palette.root_bg.blend(gpui::rgba(0x302a2370).into()), 0.0),
                    gpui::linear_color_stop(palette.root_bg.blend(gpui::rgba(0x0d0d0cb0).into()), 0.65),
                ))
            })
            .text_color(bt.text)
            .font_family(bt.font_sans.clone())
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_view_capture_key_down))
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(drop_accent)
            })
            .on_drop(cx.listener(|this, external: &ExternalPaths, window, cx| {
                this.attach_external_paths(external.paths().to_vec(), cx);
                this.focus_composer(window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.is_focused(window) {
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.emit(AgentViewEvent::Focused(this.pane_id));
                }),
            )
            .flex()
            .flex_col()
            .child(width_tracker)
            .when_some(top_reactive_line, |el, line| el.child(line))
            .when_some(standard_top_bar, |el, bar| el.child(bar))
            .child(body)
            .when_some(history, |el, overlay| el.child(overlay))
            .when_some(customize_drawer, |el, drawer| el.child(drawer))
            .when_some(context_modal, |el, modal| el.child(modal))
            .when_some(model_picker_modal, |el, modal| el.child(modal))
            .when_some(provider_picker_modal, |el, modal| el.child(modal))
            .when_some(usage_modal, |el, modal| el.child(modal))
            .into_any_element()
    }
}

// ── Small Visual Primitives ────────────────────────────────────────────────

fn is_ctrl_c_exit_keystroke(ks: &gpui::Keystroke) -> bool {
    ks.key.eq_ignore_ascii_case("c")
        && ks.modifiers.control
        && !ks.modifiers.platform
        && !ks.modifiers.alt
        && !ks.modifiers.shift
}

fn step_picker_selection(current: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = current.min(len - 1);
    if down {
        (cur + 1) % len
    } else if cur == 0 {
        len - 1
    } else {
        cur - 1
    }
}

fn pi_thinking_settings_changed(
    prev_pi: &PiSettings,
    next_pi: &PiSettings,
    prev_effective_thinking: PiThinkingLevel,
) -> bool {
    next_pi.default_thinking_level != prev_pi.default_thinking_level
        || (next_pi == prev_pi && next_pi.default_thinking_level != prev_effective_thinking)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AgentSurfacePalette {
    root_bg: Hsla,
    header_bg: Hsla,
    user_bubble_bg: Hsla,
    card_bg: Hsla,
    terminal_well_bg: Hsla,
    composer_bg: Hsla,
    border_subtle: Hsla,
    accent_tint: Hsla,
}

fn agent_pane_alpha(vibrancy: bool, window: f32, tint: u8) -> f32 {
    // The workspace already paints the frosted shell. Like the sidebar, leave it
    // uncovered by default; only layer the user's selected theme tint over it.
    if !vibrancy || window >= 0.99 || tint >= 100 {
        return 1.0;
    }
    f32::from(tint) / 100.0
}

fn resolve_agent_surface_palette(
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
) -> AgentSurfacePalette {
    let is_dark = bt.appearance.is_dark();
    let slug = if is_dark {
        surface.dark_surface_theme.as_str()
    } else {
        surface.light_surface_theme.as_str()
    };
    let c = |hex: u32| -> Hsla { gpui::rgb(hex).into() };
    let border_subtle = bt.border_faint;
    let accent_tint = bt.accent.opacity(if is_dark { 0.14 } else { 0.11 });

    match slug.trim().to_ascii_lowercase().as_str() {
        "charcoal" if is_dark => AgentSurfacePalette {
            root_bg: c(0x171614),
            header_bg: c(0x171614),
            user_bubble_bg: c(0x302e2b),
            card_bg: c(0x232220),
            terminal_well_bg: c(0x11100f),
            composer_bg: c(0x242320),
            border_subtle: c(0x3c3935),
            accent_tint,
        },
        "tokyo-night" if is_dark => AgentSurfacePalette {
            root_bg: c(0x131726),
            header_bg: c(0x131726),
            user_bubble_bg: c(0x222842),
            card_bg: c(0x181d30),
            terminal_well_bg: c(0x15192a),
            composer_bg: c(0x1a1f36),
            border_subtle: c(0x252b44),
            accent_tint,
        },
        "catppuccin-mocha" if is_dark => AgentSurfacePalette {
            root_bg: c(0x181825),
            header_bg: c(0x181825),
            user_bubble_bg: c(0x292a3d),
            card_bg: c(0x1e1e2e),
            terminal_well_bg: c(0x1a1a28),
            composer_bg: c(0x212134),
            border_subtle: c(0x2c2d42),
            accent_tint,
        },
        "rose-pine" if is_dark => AgentSurfacePalette {
            root_bg: c(0x161422),
            header_bg: c(0x161422),
            user_bubble_bg: c(0x26233a),
            card_bg: c(0x1f1d2e),
            terminal_well_bg: c(0x1b1929),
            composer_bg: c(0x211f32),
            border_subtle: c(0x2d2942),
            accent_tint,
        },
        "nord" if is_dark => AgentSurfacePalette {
            root_bg: c(0x242933),
            header_bg: c(0x242933),
            user_bubble_bg: c(0x353c4a),
            card_bg: c(0x2b303c),
            terminal_well_bg: c(0x272c37),
            composer_bg: c(0x2e3440),
            border_subtle: c(0x373e4d),
            accent_tint,
        },
        "gruvbox-dark" if is_dark => AgentSurfacePalette {
            root_bg: c(0x1d2021),
            header_bg: c(0x1d2021),
            user_bubble_bg: c(0x32302f),
            card_bg: c(0x252525),
            terminal_well_bg: c(0x212222),
            composer_bg: c(0x282828),
            border_subtle: c(0x343330),
            accent_tint,
        },
        "dracula" if is_dark => AgentSurfacePalette {
            root_bg: c(0x1e1f2b),
            header_bg: c(0x1e1f2b),
            user_bubble_bg: c(0x313347),
            card_bg: c(0x252736),
            terminal_well_bg: c(0x212330),
            composer_bg: c(0x282a36),
            border_subtle: c(0x333548),
            accent_tint,
        },
        "dark" if is_dark => AgentSurfacePalette {
            root_bg: c(0x0b0c10),
            header_bg: c(0x0b0c10),
            user_bubble_bg: c(0x1b1e28),
            card_bg: c(0x12141b),
            terminal_well_bg: c(0x0f1117),
            composer_bg: c(0x14161e),
            border_subtle: c(0x20222c),
            accent_tint,
        },
        "catppuccin-latte" if !is_dark => AgentSurfacePalette {
            root_bg: c(0xeff1f5),
            header_bg: c(0xeff1f5),
            user_bubble_bg: c(0xdce0e8),
            card_bg: c(0xe6e9ef),
            terminal_well_bg: c(0xdce0e8),
            composer_bg: c(0xf5f7fa),
            border_subtle,
            accent_tint,
        },
        "rose-pine-dawn" if !is_dark => AgentSurfacePalette {
            root_bg: c(0xfaf4ed),
            header_bg: c(0xfaf4ed),
            user_bubble_bg: c(0xf2e9e1),
            card_bg: c(0xfffaf3),
            terminal_well_bg: c(0xf2e9e1),
            composer_bg: c(0xfffaf3),
            border_subtle,
            accent_tint,
        },
        "nord-light" if !is_dark => AgentSurfacePalette {
            root_bg: c(0xeceff4),
            header_bg: c(0xeceff4),
            user_bubble_bg: c(0xd8dee9),
            card_bg: c(0xe5e9f0),
            terminal_well_bg: c(0xd8dee9),
            composer_bg: c(0xf4f6fa),
            border_subtle,
            accent_tint,
        },
        "solarized-light" if !is_dark => AgentSurfacePalette {
            root_bg: c(0xfdf6e3),
            header_bg: c(0xfdf6e3),
            user_bubble_bg: c(0xeee8d5),
            card_bg: c(0xf5efdc),
            terminal_well_bg: c(0xeee8d5),
            composer_bg: c(0xfaf3e0),
            border_subtle,
            accent_tint,
        },
        "github-light" if !is_dark => AgentSurfacePalette {
            root_bg: c(0xffffff),
            header_bg: c(0xffffff),
            user_bubble_bg: c(0xeef1f5),
            card_bg: c(0xf6f8fa),
            terminal_well_bg: c(0xf0f3f6),
            composer_bg: c(0xf8fafc),
            border_subtle,
            accent_tint,
        },
        // Default ("titanium", "light", "auto", etc.) follows the app's global Appearance & M3 theme.
        _ => AgentSurfacePalette {
            root_bg: bt.bg,
            header_bg: bt.bg,
            user_bubble_bg: bt.surface_raised,
            card_bg: bt.surface,
            terminal_well_bg: bt.terminal_bg,
            composer_bg: bt.surface_raised,
            border_subtle,
            accent_tint,
        },
    }
}

fn render_activity_indicator(
    id: String,
    motion: AgentMotionMode,
    painter: &Painter,
    bt: &BezelTheme,
    cx: &mut App,
) -> AnyElement {
    match motion {
        AgentMotionMode::Off => div()
            .size(px(6.0))
            .rounded_full()
            .flex_none()
            .bg(bt.accent.opacity(0.72))
            .into_any_element(),
        AgentMotionMode::Reduced => status_dot(bt.accent).into_any_element(),
        AgentMotionMode::Full => {
            mini_gradient_spinner(id, 2.0, *painter, cx).into_any_element()
        }
    }
}

fn map_fallback_syntax_kind(kind: SyntaxKind) -> Option<HighlightKind> {
    match kind {
        SyntaxKind::Plain => None,
        SyntaxKind::Keyword => Some(HighlightKind::Keyword),
        SyntaxKind::TypeName => Some(HighlightKind::TypeName),
        SyntaxKind::StringLit => Some(HighlightKind::String),
        SyntaxKind::Comment => Some(HighlightKind::Comment),
        SyntaxKind::Number => Some(HighlightKind::Number),
        SyntaxKind::Function => Some(HighlightKind::Function),
        SyntaxKind::Macro => Some(HighlightKind::MacroName),
    }
}

fn editorial_dark_syntax_color(kind: HighlightKind) -> Hsla {
    match kind {
        HighlightKind::Keyword => gpui::rgb(0x7aa2f7).into(),
        HighlightKind::Function | HighlightKind::MacroName => gpui::rgb(0x6cb6ff).into(),
        HighlightKind::String => gpui::rgb(0xd8a657).into(),
        HighlightKind::Number | HighlightKind::Constant => gpui::rgb(0xd9a96c).into(),
        HighlightKind::TypeName | HighlightKind::TypeBuiltin => gpui::rgb(0x90b8d8).into(),
        HighlightKind::Operator | HighlightKind::Punctuation => gpui::rgb(0x8c93a8).into(),
        HighlightKind::Comment => gpui::rgb(0x636978).into(),
        _ => gpui::rgb(0xd8dce4).into(),
    }
}

fn parse_inline_code_segments(input: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(open) = rest.find('`') {
        let before = &rest[..open];
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('`') {
            if !before.is_empty() {
                out.push((false, before));
            }
            let code = &after_open[..close];
            if !code.is_empty() {
                out.push((true, code));
            }
            rest = &after_open[close + 1..];
        } else {
            break;
        }
    }
    if !rest.is_empty() {
        out.push((false, rest));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkingInlineSegment<'a> {
    Plain(&'a str),
    Bold(&'a str),
    Code(&'a str),
}

fn parse_thinking_heading_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_hashes) = trimmed.strip_prefix('#') {
        let rest = after_hashes.trim_start_matches('#');
        if rest.starts_with(' ') {
            let heading = rest.trim().trim_matches('*').trim();
            if !heading.is_empty() {
                return Some(heading);
            }
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("**")
        .and_then(|s| s.strip_suffix("**"))
    {
        let heading = inner.trim();
        if !heading.is_empty() && !heading.contains("**") && !heading.contains('\n') {
            return Some(heading);
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("__")
        .and_then(|s| s.strip_suffix("__"))
    {
        let heading = inner.trim();
        if !heading.is_empty() && !heading.contains("__") && !heading.contains('\n') {
            return Some(heading);
        }
    }
    None
}

fn push_bold_split_segments<'a>(input: &'a str, out: &mut Vec<ThinkingInlineSegment<'a>>) {
    let mut rest = input;
    while !rest.is_empty() {
        let next_star = rest.find("**");
        let next_under = rest.find("__");
        let (pos, delim) = match (next_star, next_under) {
            (Some(a), Some(b)) if a <= b => (a, "**"),
            (Some(_), Some(b)) => (b, "__"),
            (Some(a), None) => (a, "**"),
            (None, Some(b)) => (b, "__"),
            (None, None) => {
                out.push(ThinkingInlineSegment::Plain(rest));
                return;
            }
        };
        if pos > 0 {
            out.push(ThinkingInlineSegment::Plain(&rest[..pos]));
        }
        let after_open = &rest[pos + delim.len()..];
        if let Some(close) = after_open.find(delim) {
            let inner = &after_open[..close];
            if !inner.is_empty() {
                out.push(ThinkingInlineSegment::Bold(inner));
            }
            rest = &after_open[close + delim.len()..];
        } else {
            // Unclosed marker — keep remaining plain text cleanly without looping
            out.push(ThinkingInlineSegment::Plain(after_open));
            return;
        }
    }
}

fn parse_thinking_inline_segments(input: &str) -> Vec<ThinkingInlineSegment<'_>> {
    let mut out = Vec::new();
    for (is_code, seg) in parse_inline_code_segments(input) {
        if is_code {
            out.push(ThinkingInlineSegment::Code(seg));
        } else {
            push_bold_split_segments(seg, &mut out);
        }
    }
    out
}

fn render_editorial_thinking_paragraph(
    text: &str,
    prose_scale: f32,
    text_color: Hsla,
    is_dark: bool,
    bt: &BezelTheme,
) -> AnyElement {
    let segments = parse_thinking_inline_segments(text);
    let has_rich_runs = segments
        .iter()
        .any(|s| matches!(s, ThinkingInlineSegment::Code(_) | ThinkingInlineSegment::Bold(_)));
    if !has_rich_runs {
        return div()
            .w_full()
            .italic()
            .text_size(px(12.5 * prose_scale))
            .line_height(px(19.5 * prose_scale))
            .text_color(text_color)
            .child(text.to_string())
            .into_any_element();
    }

    let mut italic_sans = font(ui_font_sans(bt));
    italic_sans.style = FontStyle::Italic;
    let mut bold_italic_sans = font(ui_font_sans(bt));
    bold_italic_sans.style = FontStyle::Italic;
    bold_italic_sans.weight = FontWeight::SEMIBOLD;
    let mut plain_mono = font(ui_font_mono(bt));
    plain_mono.style = FontStyle::Normal;

    let bold_fg: Hsla = if is_dark {
        gpui::rgb(0xc8cdd8).into()
    } else {
        bt.text
    };
    let code_fg: Hsla = if is_dark {
        gpui::rgb(0x8fa8f8).into()
    } else {
        bt.accent
    };
    let code_bg: Hsla = if is_dark {
        gpui::rgb(0x20232e).into()
    } else {
        bt.surface_raised
    };

    let mut combined = String::with_capacity(text.len() + 16);
    let mut runs = Vec::with_capacity(segments.len());
    for seg in segments {
        match seg {
            ThinkingInlineSegment::Code(code) => {
                let start = combined.len();
                combined.push(' ');
                combined.push_str(code);
                combined.push(' ');
                let len = combined.len() - start;
                runs.push(TextRun {
                    len,
                    font: plain_mono.clone(),
                    color: code_fg,
                    background_color: Some(code_bg),
                    underline: None,
                    strikethrough: None,
                });
            }
            ThinkingInlineSegment::Bold(bold) => {
                let start = combined.len();
                combined.push_str(bold);
                let len = combined.len() - start;
                runs.push(TextRun {
                    len,
                    font: bold_italic_sans.clone(),
                    color: bold_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            ThinkingInlineSegment::Plain(plain) => {
                let start = combined.len();
                combined.push_str(plain);
                let len = combined.len() - start;
                runs.push(TextRun {
                    len,
                    font: italic_sans.clone(),
                    color: text_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
        }
    }

    div()
        .w_full()
        .text_size(px(12.5 * prose_scale))
        .line_height(px(19.5 * prose_scale))
        .text_color(text_color)
        .child(StyledText::new(SharedString::from(combined)).with_runs(runs))
        .into_any_element()
}

fn render_cleaned_thinking_body(
    text: &str,
    prose_scale: f32,
    text_color: Hsla,
    is_dark: bool,
    bt: &BezelTheme,
) -> Vec<AnyElement> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return Vec::new();
    }
    let heading_color: Hsla = if is_dark {
        gpui::rgb(0xbec4d0).into()
    } else {
        bt.text_muted
    };

    let mut out = Vec::new();
    for raw_para in cleaned.split("\n\n") {
        let para = raw_para.trim();
        if para.is_empty() {
            continue;
        }
        // Check if the entire paragraph is a standalone heading line (e.g. `**Considering the chart type**` or `### ...`)
        if let Some(heading) = parse_thinking_heading_line(para) {
            out.push(
                div()
                    .w_full()
                    .text_size(px(12.0 * prose_scale))
                    .line_height(px(18.0 * prose_scale))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(heading_color)
                    .child(heading.to_string())
                    .into_any_element(),
            );
            continue;
        }
        // If the first line of a multi-line paragraph is a heading line, split it cleanly from the body
        if let Some((first_line, rest)) = para.split_once('\n')
            && let Some(heading) = parse_thinking_heading_line(first_line)
        {
            out.push(
                div()
                    .w_full()
                    .text_size(px(12.0 * prose_scale))
                    .line_height(px(18.0 * prose_scale))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(heading_color)
                    .child(heading.to_string())
                    .into_any_element(),
            );
            let rest_trimmed = rest.trim();
            if !rest_trimmed.is_empty() {
                out.push(render_editorial_thinking_paragraph(
                    rest_trimmed,
                    prose_scale,
                    text_color,
                    is_dark,
                    bt,
                ));
            }
            continue;
        }

        out.push(render_editorial_thinking_paragraph(
            para,
            prose_scale,
            text_color,
            is_dark,
            bt,
        ));
    }
    out
}

fn render_bottom_fade_expand(
    id: SharedString,
    fade_bg: Hsla,
    is_dark: bool,
    bt: &BezelTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let label_col: Hsla = if is_dark {
        gpui::rgb(0x888d99).into()
    } else {
        bt.text_muted
    };
    let icon_col: Hsla = if is_dark {
        gpui::rgb(0x6d7280).into()
    } else {
        bt.text_faint
    };

    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(32.0))
        .flex()
        .flex_col()
        .justify_end()
        .child(div().w_full().h(px(10.0)).bg(fade_bg.opacity(0.35)))
        .child(div().w_full().h(px(10.0)).bg(fade_bg.opacity(0.75)))
        .child(div().w_full().h(px(12.0)).bg(fade_bg.opacity(0.97)))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_end()
                .justify_center()
                .pb(px(3.0))
                .child(
                    div()
                        .id(id)
                        .px(px(8.0))
                        .py(px(1.5))
                        .rounded(px(4.5))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(on_click)
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(label_col)
                                .child("Expand"),
                        )
                        .child(
                            bicons::icon(glyph::ChevronDown)
                                .size(px(10.5))
                                .text_color(icon_col),
                        ),
                ),
        )
        .into_any_element()
}

fn split_display_file_path(
    raw_path: &str,
    max_dir_segments: Option<usize>,
) -> (Option<String>, String, Option<String>) {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return (None, "file".to_string(), None);
    }

    // Detect scheme URIs like `skill://ste80-humanizer` or `local://0.log:raw:1`
    if let Some(scheme_idx) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_idx + 3..];
        if !after_scheme.contains('/') {
            let prefix = trimmed[..scheme_idx + 3].to_string();
            return (Some(prefix), after_scheme.to_string(), None);
        }
    }

    // Separate trailing `:120-320` or `:42` line range after the final path segment.
    let last_slash = trimmed.rfind('/');
    let tail_start = last_slash.map_or(0, |i| i + 1);
    let tail = &trimmed[tail_start..];
    let (path_no_range, range_suffix) = if let Some(colon) = tail.find(':') {
        let candidate = &tail[colon + 1..];
        let is_range = !candidate.is_empty()
            && candidate
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c == ',');
        if is_range {
            (
                &trimmed[..tail_start + colon],
                Some(format!(":{candidate}")),
            )
        } else {
            (trimmed, None)
        }
    } else {
        (trimmed, None)
    };

    if let Some(slash) = path_no_range.rfind('/') {
        let raw_dir = &path_no_range[..=slash];
        let file = path_no_range[slash + 1..].to_string();
        let dir = if let Some(max_segs) = max_dir_segments {
            let segs: Vec<&str> = raw_dir
                .trim_end_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if segs.len() > max_segs {
                let kept = &segs[segs.len() - max_segs..];
                format!("{}/", kept.join("/"))
            } else {
                raw_dir.to_string()
            }
        } else {
            raw_dir.to_string()
        };
        if file.is_empty() {
            (None, path_no_range.to_string(), range_suffix)
        } else {
            (Some(dir), file, range_suffix)
        }
    } else {
        (None, path_no_range.to_string(), range_suffix)
    }
}

fn extract_read_line_range_from_input(input: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(input.trim()).ok()?;
    let obj = val.as_object()?;
    let offset = obj
        .get("offset")
        .or_else(|| obj.get("start_line"))
        .or_else(|| obj.get("StartLine"))
        .and_then(|v| v.as_u64());
    let limit = obj.get("limit").and_then(|v| v.as_u64());
    let end_line = obj
        .get("end_line")
        .or_else(|| obj.get("EndLine"))
        .and_then(|v| v.as_u64());
    match (offset, end_line, limit) {
        (Some(start), Some(end), _) if end >= start => Some(format!(":{start}-{end}")),
        (Some(start), None, Some(lim)) if lim > 0 => {
            Some(format!(":{start}-{}", start.saturating_add(lim).saturating_sub(1)))
        }
        (Some(start), None, None) if start > 1 => Some(format!(":{start}")),
        _ => None,
    }
}

fn format_elapsed_clock_ms(ms: u64) -> String {
    let total_secs = ms / 1_000;
    if total_secs >= 60 {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs}s")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

fn build_code_highlight_runs(
    code: &str,
    lang: &str,
    monochrome: bool,
    bt: &BezelTheme,
) -> Vec<TextRun> {
    ensure_agent_shell_syntax_grammars();
    let is_dark = bt.appearance.is_dark();
    let default_fg: Hsla = if is_dark {
        gpui::rgb(0xd8dce4).into()
    } else {
        bt.text
    };
    let mono = font(ui_font_mono(bt));
    let make_run = |len: usize, color: Hsla| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let spans: Vec<(Range<usize>, HighlightKind)> =
        if let Some(ts_spans) = bezel_syntax::highlight(code, lang).filter(|s| !s.is_empty()) {
            ts_spans
        } else {
            let mut out = Vec::new();
            let mut offset = 0usize;
            for line in code.split_inclusive('\n') {
                let line_body = line.strip_suffix('\n').unwrap_or(line);
                let mut col = 0usize;
                for tok in tokenize_code_line(line_body, lang) {
                    let tok_len = tok.text.len();
                    if let Some(hk) = map_fallback_syntax_kind(tok.kind) {
                        let start = offset + col;
                        let end = start + tok_len;
                        if start < end && end <= code.len() {
                            out.push((start..end, hk));
                        }
                    }
                    col += tok_len;
                }
                offset += line.len();
            }
            out
        };

    let total = code.len();
    let mut runs = Vec::new();
    let mut pos = 0usize;
    for (range, kind) in spans {
        let start = range.start.min(total);
        let end = range.end.min(total);
        if end <= pos
            || start >= end
            || !code.is_char_boundary(start)
            || !code.is_char_boundary(end)
        {
            continue;
        }
        let s = start.max(pos);
        if !code.is_char_boundary(s) || s >= end {
            continue;
        }
        if s > pos {
            runs.push(make_run(s - pos, default_fg));
        }
        let color = if monochrome {
            match kind {
                HighlightKind::Comment | HighlightKind::Punctuation | HighlightKind::Operator => {
                    bt.text_muted
                }
                _ => default_fg,
            }
        } else if is_dark {
            editorial_dark_syntax_color(kind)
        } else {
            bt.syntax.color(kind)
        };
        runs.push(make_run(end - s, color));
        pos = end;
    }
    if pos < total {
        runs.push(make_run(total - pos, default_fg));
    }
    runs
}

fn render_highlighted_code_block(
    code: &str,
    lang: &str,
    highlight_enabled: bool,
    monochrome: bool,
    bt: &BezelTheme,
) -> AnyElement {
    if !highlight_enabled || code.is_empty() {
        return div().child(code.to_string()).into_any_element();
    }
    let runs = build_code_highlight_runs(code, lang, monochrome, bt);
    if runs.is_empty() {
        div().child(code.to_string()).into_any_element()
    } else {
        StyledText::new(SharedString::from(code.to_string()))
            .with_runs(runs)
            .into_any_element()
    }
}

fn parse_hunk_header_starts(header: &str) -> (u32, u32) {
    let mut old_start = 1u32;
    let mut new_start = 1u32;
    for part in header.split_whitespace() {
        if let Some(rest) = part.strip_prefix('-')
            && let Some(num) = rest.split(',').next().and_then(|n| n.parse::<u32>().ok())
        {
            old_start = num;
        } else if let Some(rest) = part.strip_prefix('+')
            && let Some(num) = rest.split(',').next().and_then(|n| n.parse::<u32>().ok())
        {
            new_start = num;
        }
    }
    (old_start, new_start)
}

fn parse_inline_unified_diff_lines(unified_diff: &str) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let mut old_ln = 1u32;
    let mut new_ln = 1u32;

    for raw in unified_diff.lines() {
        if raw.starts_with("--- ")
            || raw.starts_with("+++ ")
            || raw.starts_with("diff --git ")
            || raw.starts_with("index ")
        {
            continue;
        }
        if raw.starts_with("@@") {
            let (o, n) = parse_hunk_header_starts(raw);
            old_ln = o;
            new_ln = n;
            out.push(DiffLine {
                kind: DiffLineKind::HunkHeader,
                old_line: None,
                new_line: None,
                text: raw.to_string(),
            });
        } else if let Some(body) = raw.strip_prefix('+') {
            out.push(DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(new_ln),
                text: body.to_string(),
            });
            new_ln = new_ln.saturating_add(1);
        } else if let Some(body) = raw.strip_prefix('-') {
            out.push(DiffLine {
                kind: DiffLineKind::Removed,
                old_line: Some(old_ln),
                new_line: None,
                text: body.to_string(),
            });
            old_ln = old_ln.saturating_add(1);
        } else if raw.starts_with('\\') {
            out.push(DiffLine {
                kind: DiffLineKind::Meta,
                old_line: None,
                new_line: None,
                text: raw.to_string(),
            });
        } else {
            let body = raw.strip_prefix(' ').unwrap_or(raw);
            out.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(old_ln),
                new_line: Some(new_ln),
                text: body.to_string(),
            });
            old_ln = old_ln.saturating_add(1);
            new_ln = new_ln.saturating_add(1);
        }
    }
    out
}

fn render_word_diff_styled_text(
    prefix: &str,
    segments: &[WordDiffSegment],
    fallback_text: &str,
    base_fg: Hsla,
    changed_bg: Hsla,
    bt: &BezelTheme,
) -> AnyElement {
    let mono = font(ui_font_mono(bt));
    let mut full = String::with_capacity(prefix.len() + fallback_text.len() + 8);
    let mut runs: Vec<TextRun> = Vec::new();
    if !prefix.is_empty() {
        full.push_str(prefix);
        runs.push(TextRun {
            len: prefix.len(),
            font: mono.clone(),
            color: base_fg.opacity(0.75),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    if segments.is_empty() {
        full.push_str(fallback_text);
        if !fallback_text.is_empty() {
            runs.push(TextRun {
                len: fallback_text.len(),
                font: mono,
                color: base_fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    } else {
        for seg in segments {
            if seg.text.is_empty() {
                continue;
            }
            full.push_str(&seg.text);
            runs.push(TextRun {
                len: seg.text.len(),
                font: mono.clone(),
                color: base_fg,
                background_color: seg.changed.then_some(changed_bg),
                underline: None,
                strikethrough: None,
            });
        }
    }
    if full.is_empty() {
        return div().child(" ").into_any_element();
    }
    StyledText::new(SharedString::from(full))
        .with_runs(runs)
        .into_any_element()
}

fn pi_status_separator_glyph(sep: &str, symbol_preset: &str) -> &'static str {
    let preset = symbol_preset.trim().to_ascii_lowercase();
    let ascii = preset == "ascii";
    let minimal = preset == "minimal";
    let nerd = preset == "nerd font";
    match sep.to_ascii_lowercase().as_str() {
        "dot" => {
            if ascii {
                "."
            } else if minimal {
                " "
            } else if nerd {
                "•"
            } else {
                "·"
            }
        }
        "pipe" => {
            if ascii {
                "|"
            } else if minimal {
                "/"
            } else {
                "│"
            }
        }
        "slash" => "/",
        "powerline" => {
            if ascii {
                ">"
            } else if minimal {
                "›"
            } else if nerd {
                ""
            } else {
                "▶"
            }
        }
        "none" => " ",
        _ => {
            if ascii {
                ">"
            } else if minimal {
                "·"
            } else {
                "›"
            }
        }
    }
}

fn strip_fenced_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if !in_fence {
                in_fence = true;
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("…\n");
            } else {
                in_fence = false;
            }
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

fn contrast_on(bg: Hsla) -> Hsla {
    if bg.l > 0.68 {
        gpui::black()
    } else {
        gpui::white()
    }
}

fn ghost_icon_btn(
    id: impl Into<gpui::ElementId>,
    icon_bytes: &'static [u8],
    active: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = bt.element_hover;
    div()
        .id(id)
        .size(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(bt.element_active))
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .child(
            bicons::icon(icon_bytes)
                .size(px(14.0))
                .text_color(if active { bt.text } else { bt.text_muted }),
        )
}

fn composer_pill(
    id: impl Into<gpui::ElementId>,
    active: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = bt.element_hover;
    div()
        .id(id)
        .h(px(24.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .when(active, |el| el.bg(bt.element_active))
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
}

fn initial_chat_model(cfg: &AgentHarnessSettings) -> Option<(String, String)> {
    let (provider, model) = if cfg.pi.default_model.trim().is_empty() {
        // The legacy --model override does not imply the default Pi provider.
        ("", cfg.default_model.trim())
    } else {
        (cfg.pi.default_provider.trim(), cfg.pi.default_model.trim())
    };
    let (provider, model) = model.split_once('/').unwrap_or((provider, model));
    (!model.trim().is_empty()).then(|| (provider.trim().to_owned(), model.trim().to_owned()))
}

fn chat_model_id<'a>(choice: Option<&'a (String, String)>, snap: &'a AgentTranscriptState) -> &'a str {
    // A previous turn can still be reporting its model while a new choice is pending.
    choice.map(|(_, id)| id.as_str())
        .or_else(|| snap.active_model.as_deref().filter(|id| !id.trim().is_empty()))
        .or(snap.model_name.as_deref())
        .unwrap_or_default()
        .trim()
}

// Only the runner gets this copy. Discovery, disk sync and settings edits use agent_config().
fn chat_launch_config(
    mut cfg: AgentHarnessSettings,
    choice: Option<&(String, String)>,
) -> AgentHarnessSettings {
    cfg.default_model.clear();
    cfg.pi.default_provider.clear();
    cfg.pi.default_model.clear();
    if let Some((provider, model)) = choice {
        cfg.pi.default_provider.clone_from(provider);
        // The CLI builder treats any slash as a provider prefix, including routed model IDs.
        cfg.pi.default_model = if model.contains('/') && !provider.is_empty() {
            format!("{provider}/{model}")
        } else {
            model.clone()
        };
    }
    cfg
}

fn backend_glyph(_backend: AgentBackend) -> &'static [u8] {
    glyph::Sparkles
}

fn mode_dot_color(mode: AgentMode, bt: &BezelTheme) -> Hsla {
    match mode {
        AgentMode::Auto => bt.accent,
        AgentMode::AcceptEdits => bt.success,
        AgentMode::Plan => bt.text_muted,
        AgentMode::Bypass => bt.warning,
    }
}

// ── Centered Emu Brand Hero & Editorial Empty State ────────────────────────

fn render_transcript_brand_hero(backend: AgentBackend, bt: &BezelTheme) -> AnyElement {
    let brand_word = backend.hero_title();
    let brand_subtitle = backend.hero_tip();

    div()
        .w_full()
        .pt(px(14.0))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(
                    bicons::icon(backend_glyph(backend))
                        .size(px(24.0))
                        .text_color(bt.accent),
                )
                .child(
                    div()
                        .text_size(px(23.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child(brand_word),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .text_center()
                .child(brand_subtitle),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_editorial_empty_state(
    backend: AgentBackend,
    cwd_basename: &str,
    git_branch: Option<&str>,
    hero_style: AgentEmptyHeroStyle,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let subtitle = match git_branch {
        Some(branch) => format!("{cwd_basename} ({branch})"),
        None => cwd_basename.to_string(),
    };
    let minimal_prompt = backend.hero_tip();

    match hero_style {
        AgentEmptyHeroStyle::Blank => div().flex_1().min_h_0().w_full().into_any_element(),
        AgentEmptyHeroStyle::Minimal => div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .pb(px(22.0))
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Sparkles)
                            .size(px(14.0))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child(backend.hero_title()),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(bt.text_muted)
                    .text_center()
                    .child(minimal_prompt),
            )
            .child(
                div()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0))
                    .text_color(bt.text_muted)
                    .max_w_full()
                    .truncate()
                    .child(subtitle),
            )
            .into_any_element(),
        AgentEmptyHeroStyle::TernBrand => div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .pb(px(42.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(560.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(render_transcript_brand_hero(backend, bt))
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .max_w_full()
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .into_any_element(),
        AgentEmptyHeroStyle::Suggestions => div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .pb(px(36.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(640.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.0))
                    .child(render_transcript_brand_hero(backend, bt))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .text_color(bt.text_muted)
                                    .child("Choose a starting point"),
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(bt.text_muted)
                                    .max_w_full()
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(6.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .children(EMPTY_SUGGESTIONS.iter().enumerate().map(
                                |(idx, (label, prompt))| {
                                    let prompt_owned = (*prompt).to_string();
                                    div()
                                        .id(SharedString::from(format!(
                                            "agent-empty-sug-{pane_key}-{idx}"
                                        )))
                                        .px(px(12.0))
                                        .py(px(7.0))
                                        .rounded(px(8.0))
                                        .bg(palette.card_bg)
                                        .border_1()
                                        .border_color(palette.border_subtle)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .text_size(px(12.0))
                                        .text_color(bt.text_muted)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.composer_input.update(cx, |input, cx| {
                                                let draft = input.value();
                                                let value = if draft.trim().is_empty() {
                                                    prompt_owned.clone()
                                                } else {
                                                    format!("{draft}\n{prompt_owned}")
                                                };
                                                input.set_value(value, cx);
                                            });
                                            this.focus_composer(window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(*label)
                                },
                            )),
                    ),
            )
            .into_any_element(),
    }
}

// ── Calm Editorial Transcript Rendering ────────────────────────────────────

struct TranscriptItemFlags {
    is_streaming: bool,
    is_search_match: bool,
    is_active_search_match: bool,
    is_last_assistant: bool,
}

#[allow(clippy::too_many_arguments)]
fn render_transcript_item(
    item: &TranscriptItem,
    snap: &AgentTranscriptState,
    cfg: &AgentHarnessSettings,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    backend: AgentBackend,
    pane_key: u64,
    flags: TranscriptItemFlags,
    copied_item_key: Option<u64>,
    artifact_cache: &HashMap<PathBuf, ArtifactLoadState>,
    artifact_source_view: &HashSet<Uuid>,
    cwd: &Path,
    now_ms: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let item_id = item.id();
    let item_key = item_id.as_u64_pair().0;
    let scoped_key = pane_key.wrapping_mul(31) ^ item_key;
    let is_copied = copied_item_key == Some(item_key);
    let hover_bg = bt.element_hover;
    let positive_tone: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else {
        bt.success
    };

    let body: AnyElement = match item {
        // User turn: configurable alignment (`RightPill` / `LeftCard` / `FullBand`) & style (`SoftFill` / `Bordered` / `AccentTint` / `Minimal`)
        TranscriptItem::UserPrompt {
            text, attachments, ..
        } => {
            let copy_text = if text.trim().is_empty() && !attachments.is_empty() {
                attachments
                    .iter()
                    .map(|att| att.path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                text.clone()
            };
            let retry_text = text.clone();
            let retry_attachments = attachments.clone();
            let group_name = SharedString::from(format!("user-turn-{pane_key}-{item_key}"));
            let py = surface.density.message_pad_y_px();
            let prose_scale = surface.prose_font_scale.clamp(0.85, 1.30);

            let actions = div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_none()
                .opacity(if is_copied { 1.0 } else { 0.0 })
                .group_hover(group_name.clone(), |s| s.opacity(1.0))
                .child(
                    div()
                        .id(("agent-copy-user", scoped_key))
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(move |window, cx| {
                            Tooltip::text(
                                if is_copied { "Copied" } else { "Copy" },
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy_transcript_text(item_key, copy_text.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(if is_copied {
                                glyph::Check
                            } else {
                                glyph::Copy
                            })
                            .size(px(11.5))
                            .text_color(if is_copied {
                                positive_tone
                            } else {
                                bt.text_muted
                            }),
                        ),
                )
                .child(
                    div()
                        .id(("agent-retry-user", scoped_key))
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| Tooltip::text("Retry prompt", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_prompt_with_attachments(
                                retry_text.clone(),
                                retry_attachments.clone(),
                                cx,
                            );
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(glyph::RotateCcw)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        ),
                );

            let is_dark = bt.appearance.is_dark();
            let radius = match surface.user_bubble_alignment {
                UserBubbleAlignment::RightPill | UserBubbleAlignment::LeftCard => 16.0,
                UserBubbleAlignment::FullBand => 14.0,
            };
            let bubble_py = match surface.density {
                AgentLayoutDensity::Compact => 7.0,
                AgentLayoutDensity::Balanced => 8.0,
                AgentLayoutDensity::Comfortable => 10.0,
            };
            let _ = py;
            let bubble_text_col: Hsla = if is_dark {
                gpui::rgb(0xeeeae6).into()
            } else {
                bt.text
            };

            let has_text = !text.trim().is_empty();
            let show_inline_images = cfg.pi.appearance.show_inline_images;
            let attachments_strip: Option<AnyElement> = (!attachments.is_empty()).then(|| {
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .when(has_text, |el| el.pb(px(6.0)))
                    .children(attachments.iter().enumerate().map(|(idx, att)| {
                        let path_for_img = att.path.clone();
                        let path_for_open = att.path.clone();
                        let file_name = att.file_name.clone();
                        let tip_label = format!("Click to open {}", att.file_name);
                        let thumb_key = scoped_key.wrapping_mul(31).wrapping_add(idx as u64);
                        if show_inline_images {
                            div()
                                .id(("agent-user-att", thumb_key))
                                .w(px(120.0))
                                .h(px(84.0))
                                .rounded(px(8.0))
                                .overflow_hidden()
                                .border_1()
                                .border_color(palette.border_subtle)
                                .bg(palette.card_bg)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .tooltip(move |window, cx| Tooltip::text(tip_label.clone(), window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_attachment_in_preview(path_for_open.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    img(path_for_img)
                                        .size_full()
                                        .rounded(px(7.0))
                                        .object_fit(ObjectFit::Cover),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id(("agent-user-att-chip", thumb_key))
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(palette.border_subtle)
                                .bg(palette.card_bg)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .tooltip(move |window, cx| Tooltip::text(tip_label.clone(), window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_attachment_in_preview(path_for_open.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(format!("[image: {file_name}]"))
                                .into_any_element()
                        }
                    }))
                    .into_any_element()
            });

            let bubble_content = div()
                .flex()
                .flex_col()
                .when_some(attachments_strip, |el, strip| el.child(strip))
                .when(has_text, |el| el.child(text.clone()));

            let mut bubble = div()
                .px(px(14.0))
                .py(px(bubble_py))
                .text_size(px(13.5 * prose_scale))
                .line_height(px(20.5 * prose_scale))
                .text_color(bubble_text_col);

            bubble = match surface.user_bubble_alignment {
                UserBubbleAlignment::RightPill | UserBubbleAlignment::LeftCard => {
                    bubble.max_w(gpui::relative(0.76))
                }
                UserBubbleAlignment::FullBand => bubble.w_full(),
            };

            bubble = match surface.user_bubble_style {
                UserBubbleStyle::SoftFill => bubble
                    .rounded(px(radius))
                    .bg(palette.user_bubble_bg.opacity(0.85)),
                UserBubbleStyle::Bordered => bubble
                    .rounded(px(radius))
                    .bg(palette.user_bubble_bg.opacity(0.85))
                    .border_1()
                    .border_color(palette.border_subtle.opacity(0.65)),
                UserBubbleStyle::AccentTint => bubble
                    .rounded(px(radius))
                    .bg(palette.accent_tint)
                    .border_1()
                    .border_color(bt.accent.opacity(0.28)),
                UserBubbleStyle::Minimal => bubble
                    .pl(px(10.0))
                    .pr(px(4.0))
                    .rounded(px(8.0))
                    .bg(palette.user_bubble_bg.opacity(0.36)),
            };

            match surface.user_bubble_alignment {
                UserBubbleAlignment::RightPill => div()
                    .w_full()
                    .group(group_name)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(actions)
                    .child(bubble.child(bubble_content))
                    .into_any_element(),
                UserBubbleAlignment::LeftCard => div()
                    .w_full()
                    .group(group_name)
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(6.0))
                    .child(bubble.child(bubble_content))
                    .child(actions)
                    .into_any_element(),
                UserBubbleAlignment::FullBand => div()
                    .w_full()
                    .group(group_name)
                    .child(
                        bubble
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(10.0))
                            .child(div().flex_1().min_w_0().child(bubble_content))
                            .child(actions),
                    )
                    .into_any_element(),
            }
        }

        // Thinking block: configurable style (`TernNarrative` / `CollapsiblePill` / `Hairline` / `Expanded` / `Hidden`)
        TranscriptItem::Thinking {
            text,
            collapsed,
            started_ms,
            duration_ms,
            ..
        } => {
            if surface.thinking_style == AgentThinkingStyle::Hidden {
                return div().into_any_element();
            }
            let dur_ms = if flags.is_streaming {
                now_ms.saturating_sub(*started_ms)
            } else {
                duration_ms.unwrap_or_else(|| now_ms.saturating_sub(*started_ms))
            };
            let dur_label = format_duration_ms(dur_ms);
            let trimmed_text = text.trim();
            let has_text = !trimmed_text.is_empty();
            let effective_vis =
                effective_thinking_visibility_for_surface(backend, cfg, surface);
            let effective_collapsed = is_thinking_effective_collapsed(*collapsed, effective_vis);
            let expanded = has_text && !effective_collapsed;
            let running_dot = || {
                transcript_running_dot(
                    format!("thinking-spin-{pane_key}-{item_key}"),
                    surface.motion,
                    bt,
                )
            };
            let collapsed_label = if surface.omit_thinking_summaries || !has_text {
                if flags.is_streaming {
                    "Thinking…".to_string()
                } else {
                    "Thought".to_string()
                }
            } else {
                truncate_preview_chars(&strip_inline_markdown_preview(trimmed_text), 120)
            };
            let expanded_label = if flags.is_streaming {
                "Thinking…".to_string()
            } else {
                "Thought".to_string()
            };

            let display_thought = if is_pi_family_backend(backend)
                && cfg.pi.model.prose_only_thinking
            {
                strip_fenced_code_blocks(text)
            } else {
                text.clone()
            };
            let thinking_max_h = surface.thinking_max_height_px.clamp(140, 560) as f32;
            let is_dark = bt.appearance.is_dark();
            let prose_scale = surface.prose_font_scale.clamp(0.85, 1.30);
            let thinking_body_color: Hsla = if is_dark {
                gpui::rgb(0xb6afa8).into()
            } else {
                bt.text_muted
            };
            let thinking_guide_color: Hsla = if is_dark {
                gpui::rgba(0xffffff14).into()
            } else {
                gpui::rgba(0x00000014).into()
            };

            let expanded_body = div()
                .id(("agent-thinking-body", pane_key.wrapping_mul(31) ^ item_key))
                .ml(px(10.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .py(px(3.0))
                .max_h(px(thinking_max_h))
                .overflow_y_scroll()
                .border_l_1()
                .border_color(thinking_guide_color)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(render_cleaned_thinking_body(
                    &display_thought,
                    prose_scale,
                    thinking_body_color,
                    is_dark,
                    bt,
                ));

            match surface.thinking_style {
                AgentThinkingStyle::CollapsiblePill => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .id(("agent-thinking-toggle", scoped_key))
                                    .max_w_full()
                                    .px(px(6.0))
                                    .py(px(3.5))
                                    .rounded(px(7.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_transcript_item(item_id);
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(if flags.is_streaming {
                                        running_dot()
                                    } else {
                                        bicons::icon(glyph::Sparkles)
                                            .size(px(11.0))
                                            .flex_none()
                                            .text_color(bt.text_faint)
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .italic()
                                            .text_size(px(12.0))
                                            .text_color(bt.text_muted)
                                            .truncate()
                                            .child(if expanded {
                                                expanded_label
                                            } else {
                                                collapsed_label
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint.opacity(0.7))
                                            .child("·"),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .child(dur_label),
                                    )
                                    .child(
                                        bicons::icon(if expanded {
                                            glyph::ChevronDown
                                        } else {
                                            glyph::ChevronRight
                                        })
                                        .size(px(10.5))
                                        .flex_none()
                                        .text_color(bt.text_faint),
                                    ),
                            ),
                    )
                    .when(expanded, |el| el.child(expanded_body))
                    .into_any_element(),

                AgentThinkingStyle::Hairline => div()
                    .w_full()
                    .pl(px(10.0))
                    .border_l_1()
                    .border_color(thinking_guide_color)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id(("agent-thinking-toggle", scoped_key))
                            .w_full()
                            .px(px(4.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_transcript_item(item_id);
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .when(flags.is_streaming, |el| el.child(running_dot()))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .italic()
                                            .text_size(px(12.0))
                                            .text_color(bt.text_faint)
                                            .truncate()
                                            .child(if expanded {
                                                expanded_label
                                            } else {
                                                collapsed_label
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.text_faint)
                                    .child(dur_label),
                            ),
                    )
                    .when(expanded, |el| {
                        el.child(
                            div()
                                .id(("agent-thinking-hairline", pane_key.wrapping_mul(31) ^ item_key))
                                .px(px(4.0))
                                .max_h(px(thinking_max_h))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .children(render_cleaned_thinking_body(
                                    &display_thought,
                                    prose_scale,
                                    thinking_body_color,
                                    is_dark,
                                    bt,
                                )),
                        )
                    })
                    .into_any_element(),

                AgentThinkingStyle::TernNarrative => {
                    let narrative_color = thinking_body_color;
                    let narrative_faint: Hsla = if is_dark {
                        gpui::rgb(0x99928c).into()
                    } else {
                        bt.text_faint
                    };
                    let sparkle_color: Hsla = if is_dark {
                        gpui::rgb(0xc87c6e).into()
                    } else {
                        bt.accent
                    };

                    if !surface.omit_thinking_summaries && has_text {
                        let cleaned = display_thought.trim();
                        let paragraphs: Vec<&str> = cleaned
                            .split("\n\n")
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                            .collect();
                        let paragraphs = if paragraphs.is_empty() {
                            vec![cleaned]
                        } else {
                            paragraphs
                        };
                        let estimated_lines: usize = paragraphs
                            .iter()
                            .map(|p| {
                                p.lines()
                                    .map(|l| l.chars().count().max(1).div_ceil(92))
                                    .sum::<usize>()
                                    .max(1)
                            })
                            .sum::<usize>()
                            .saturating_add(paragraphs.len().saturating_sub(1));

                        let is_long = !flags.is_streaming && estimated_lines > 7;
                        let is_clamped = is_long && effective_collapsed;
                        let collapsed_h = (6.0 * 20.5 * prose_scale).min(thinking_max_h);

                        let para_els: Vec<AnyElement> = render_cleaned_thinking_body(
                            cleaned,
                            prose_scale,
                            narrative_color,
                            is_dark,
                            bt,
                        );

                        let mut stack = div().w_full().flex().flex_col().gap(px(6.0));
                        if flags.is_streaming {
                            stack = stack.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bicons::icon(glyph::Sparkles)
                                            .size(px(12.0))
                                            .flex_none()
                                            .text_color(sparkle_color),
                                    )
                                    .child(
                                        div()
                                            .italic()
                                            .text_size(px(12.5))
                                            .text_color(narrative_faint)
                                            .child("Thinking…"),
                                    )
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(narrative_faint)
                                            .child(dur_label.clone()),
                                    ),
                            );
                        }

                        if is_clamped {
                            stack = stack.child(
                                div()
                                    .relative()
                                    .w_full()
                                    .max_h(px(collapsed_h))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .pb(px(18.0))
                                            .children(para_els),
                                    )
                                    .child(render_bottom_fade_expand(
                                        SharedString::from(format!(
                                            "agent-thinking-expand-{pane_key}-{item_key}"
                                        )),
                                        palette.root_bg,
                                        is_dark,
                                        bt,
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_transcript_item(item_id);
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    )),
                            );
                        } else if is_long {
                            stack = stack
                                .child(
                                    div()
                                        .id((
                                            "agent-thinking-narrative-scroll",
                                            pane_key.wrapping_mul(31) ^ item_key,
                                        ))
                                        .w_full()
                                        .max_h(px(thinking_max_h))
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.0))
                                        .children(para_els),
                                )
                                .child(
                                    div().w_full().flex().justify_center().child(
                                        div()
                                            .id(("agent-thinking-collapse", scoped_key))
                                            .px(px(8.0))
                                            .py(px(1.5))
                                            .rounded(px(4.5))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_transcript_item(item_id);
                                                cx.notify();
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(narrative_faint)
                                                    .child("Collapse"),
                                            )
                                            .child(
                                                bicons::icon(glyph::ChevronUp)
                                                    .size(px(10.5))
                                                    .text_color(narrative_faint),
                                            ),
                                    ),
                                );
                        } else {
                            stack = stack.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .children(para_els),
                            );
                        }

                        stack.into_any_element()
                    } else {
                        // Quiet single-line clickable italic summary when `omit_thinking_summaries` is on or text is empty
                        let summary_text = if flags.is_streaming {
                            format!("Thinking…  {dur_label}")
                        } else {
                            format!("Thought · {dur_label}")
                        };
                        let mut container = div().w_full().flex().flex_col().gap(px(6.0)).child(
                            div()
                                .id(("agent-thinking-toggle", scoped_key))
                                .w_full()
                                .py(px(2.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(has_text, |el| el.cursor_pointer())
                                .when(has_text, |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_transcript_item(item_id);
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                })
                                .when(flags.is_streaming, |el| {
                                    el.child(
                                        bicons::icon(glyph::Sparkles)
                                            .size(px(11.5))
                                            .flex_none()
                                            .text_color(sparkle_color),
                                    )
                                })
                                .child(
                                    div()
                                        .italic()
                                        .text_size(px(12.5 * prose_scale))
                                        .text_color(narrative_faint)
                                        .child(summary_text),
                                ),
                        );
                        if expanded && has_text {
                            container = container.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .children(render_cleaned_thinking_body(
                                        &display_thought,
                                        prose_scale,
                                        narrative_color,
                                        is_dark,
                                        bt,
                                    )),
                            );
                        }
                        container.into_any_element()
                    }
                }

                AgentThinkingStyle::Expanded | AgentThinkingStyle::Hidden => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id(("agent-thinking-toggle", scoped_key))
                            .w_full()
                            .px(px(4.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_transcript_item(item_id);
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        bicons::icon(if expanded {
                                            glyph::ChevronDown
                                        } else {
                                            glyph::ChevronRight
                                        })
                                        .size(px(11.0))
                                        .flex_none()
                                        .text_color(bt.text_faint),
                                    )
                                    .when(flags.is_streaming, |el| el.child(running_dot()))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .italic()
                                            .text_size(px(12.5))
                                            .text_color(bt.text_muted)
                                            .truncate()
                                            .child(if expanded {
                                                expanded_label
                                            } else {
                                                collapsed_label
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(dur_label),
                            ),
                    )
                    .when(expanded, |el| el.child(expanded_body))
                    .into_any_element(),
            }
        }

        // Tern-style configurable tool execution trace (and inline Emu artifacts)
        TranscriptItem::ToolCall { .. } => {
            let meta = snap
                .tool_metadata_for(item_id)
                .or_else(|| item.tool_metadata())
                .unwrap_or_default();
            render_tool_trace_row(
                item,
                &meta,
                &snap.subagents,
                cfg,
                surface,
                palette,
                pane_key,
                copied_item_key,
                artifact_cache,
                artifact_source_view,
                cwd,
                bt,
                cx,
            )
        }

        // Assistant turn: configurable MarkdownView prose + frozen turn duration + hover-only Copy
        TranscriptItem::AssistantText { text, .. } => {
            let copy_text = text.clone();
            let group_name = SharedString::from(format!("assistant-turn-{pane_key}-{item_key}"));
            let md_seed = pane_key.wrapping_mul(31) ^ item_key;
            let md_opts = MarkdownRenderOptions {
                prose_font_scale: surface.prose_font_scale,
                code_font_scale: surface.code_font_scale,
                large_headings: surface.large_headings,
                colorful_markdown: surface.colorful_markdown,
                render_mermaid: surface.render_mermaid,
                render_svg_figures: surface.render_svg_figures,
                render_embedded_images: surface.render_embedded_images,
            };
            let rendered_md = (!text.trim().is_empty())
                .then(|| MarkdownView::new(md_seed, text.clone()).with_options(md_opts));

            let meta_readout: Option<String> = if !flags.is_streaming {
                let mut parts: Vec<String> = Vec::new();
                if surface.show_turn_time {
                    let frozen_dur = snap.turn_duration_for(item_id).or_else(|| {
                        if flags.is_last_assistant
                            && !matches!(snap.status, AgentRunStatus::Running)
                        {
                            snap.effective_turn_duration_ms(now_ms)
                        } else {
                            None
                        }
                    });
                    if let Some(dur) = frozen_dur.filter(|&d| d > 0) {
                        parts.push(format_duration_ms(dur));
                    }
                }
                if flags.is_last_assistant && surface.show_token_usage {
                    let used = context_tokens_used(snap);
                    if used > 0 {
                        parts.push(format!("{} tok", compact_num(used)));
                    }
                }
                if flags.is_last_assistant && surface.show_token_cost {
                    let main_cost = effective_cost_usd(snap);
                    let sub_cost = snap.total_subagent_cost_usd();
                    if main_cost.is_some() || sub_cost > 0.0 {
                        let m = main_cost.unwrap_or(0.0);
                        if sub_cost > 0.0 {
                            parts.push(format!("${m:.3} (${sub_cost:.3} sub)"));
                        } else {
                            parts.push(format!("${m:.3}"));
                        }
                    }
                }
                if flags.is_last_assistant
                    && cfg.pi.appearance.show_resolved_model_badge
                    && let Some(m) = snap.active_model.as_deref().or(snap.model_name.as_deref())
                    && !m.trim().is_empty()
                {
                    parts.push(m.to_string());
                }
                (!parts.is_empty()).then(|| parts.join(" · "))
            } else {
                None
            };

            let inline_copy = !flags.is_last_assistant || snap.status == AgentRunStatus::Running;
            div()
                .w_full()
                .group(group_name.clone())
                .flex()
                .when(!inline_copy, |d| d.flex_col())
                .gap(px(4.0))
                .when_some(rendered_md, |el, md| {
                    el.child(
                        div()
                            .min_w_0()
                            .py(px(3.0))
                            .when(inline_copy, |d| d.flex_1())
                            .when(!inline_copy, |d| d.w_full())
                            .child(md),
                    )
                })
                .when(!flags.is_streaming && !text.trim().is_empty(), |el| {
                    let keep_footer_visible = is_copied || (!inline_copy && meta_readout.is_some());
                    el.child(
                        div()
                            .flex_none()
                            .when(!inline_copy, |d| d.pt(px(2.0)))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .opacity(if keep_footer_visible { 1.0 } else { 0.0 })
                            .group_hover(group_name.clone(), |s| s.opacity(1.0))
                            .child(
                                div()
                                    .id(("agent-copy-asst", scoped_key))
                                    .h(px(22.0))
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .opacity(if is_copied { 1.0 } else { 0.55 })
                                    .hover(move |s| s.bg(hover_bg).opacity(1.0))
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            if is_copied { "Copied" } else { "Copy markdown" },
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_transcript_text(item_key, copy_text.clone(), cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(if is_copied {
                                            glyph::Check
                                        } else {
                                            glyph::Copy
                                        })
                                        .size(px(11.0))
                                        .text_color(
                                            if is_copied {
                                                positive_tone
                                            } else {
                                                bt.text_faint
                                            },
                                        ),
                                    )
                                    .when(!inline_copy, |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(if is_copied {
                                                    positive_tone
                                                } else {
                                                    bt.text_faint
                                                })
                                                .child(if is_copied { "Copied" } else { "Copy" }),
                                        )
                                    }),
                            )
                            .when_some(meta_readout.filter(|_| !inline_copy), |row, readout| {
                                row.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .min_w_0()
                                        .truncate()
                                        .child(readout),
                                )
                            }),
                    )
                })
                .into_any_element()
        }

        TranscriptItem::SystemNotice {
            text,
            is_error,
            is_info,
            ..
        } => {
            if *is_error {
                bt.error_strip(text.clone()).mt(px(0.0)).into_any_element()
            } else if *is_info {
                let lines: Vec<String> = text.lines().map(str::to_string).collect();
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .children(lines.into_iter().map(|line| {
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .line_height(px(16.5))
                            .text_color(bt.text)
                            .child(line)
                    }))
                    .into_any_element()
            } else {
                bt.warning_strip(text.clone()).mt(px(0.0)).into_any_element()
            }
        }

        TranscriptItem::IrcMessage {
            from,
            to,
            body,
            channel,
            ..
        } => {
            let from_tone: Hsla = if bt.appearance.is_dark() {
                gpui::rgb(0x8b7cf6).into()
            } else {
                gpui::rgb(0x7c3aed).into()
            };
            let verb = match channel.as_str() {
                "relay" => "relayed",
                "progress" => "progress",
                "autoreply" => "auto-replied",
                "workpool" => "work pool",
                _ => "injected",
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .py(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            bicons::icon(glyph::MessageSquare)
                                .size(px(11.5))
                                .flex_none()
                                .text_color(bt.text_faint),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child("IRC"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(from_tone)
                                .child(from.clone()),
                        )
                        .when_some(to.clone(), |el, t| {
                            el.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(bt.text_faint)
                                    .child(format!("→ {t}")),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_faint)
                                .child(verb),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .pl(px(17.0))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.5 * surface.code_font_scale))
                        .line_height(px(17.0 * surface.code_font_scale))
                        .text_color(bt.text_muted)
                        .child(body.clone()),
                )
                .into_any_element()
        }
    };

    let highlighted = flags.is_search_match || flags.is_active_search_match;
    div()
        .id(("agent-item", pane_key.wrapping_mul(31) ^ item_key))
        .w_full()
        .flex_none()
        .when(highlighted, |el| {
            el.p(px(8.0))
                .rounded(px(10.0))
                .bg(if flags.is_active_search_match {
                    bt.element_active
                } else {
                    palette.card_bg
                })
                .border_1()
                .border_color(if flags.is_active_search_match {
                    bt.accent
                } else {
                    bt.border_strong
                })
        })
        .child(body)
        .into_any_element()
}

// ── Tern-Style Compact Tool Trace & Dedicated Tool Cards ───────────────────

fn transcript_secondary(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        gpui::rgb(0xada69f).into()
    } else {
        bt.text_muted
    }
}

fn transcript_running_dot(id: String, motion: AgentMotionMode, bt: &BezelTheme) -> AnyElement {
    use gpui::{Animation, AnimationExt};

    let violet = if bt.appearance.is_dark() {
        0xb39af9
    } else {
        0x7653c7
    };
    let dot = div()
        .size(px(7.0))
        .flex_none()
        .rounded_full()
        .bg(gpui::rgb(violet));
    if matches!(motion, AgentMotionMode::Full) {
        dot.with_animation(
            SharedString::from(id),
            Animation::new(Duration::from_millis(1400)).repeat(),
            |dot, t| dot.opacity(0.75 + 0.25 * (t * std::f32::consts::TAU).cos()),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_file_read_tree_row(
    id: SharedString,
    raw_path: String,
    lines_hint: Option<String>,
    status: ToolCallStatus,
    is_last: bool,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;
    let (dir_part, file_part, range_part) = split_display_file_path(&raw_path, Some(4));
    let tooltip_path = raw_path.clone();

    let guide_col: Hsla = if is_dark {
        gpui::rgb(0x4c5160).into()
    } else {
        bt.text_faint.opacity(0.65)
    };
    let dir_col = transcript_secondary(bt);
    let file_col: Hsla = if matches!(status, ToolCallStatus::Failed) {
        bt.danger
    } else if is_dark {
        gpui::rgb(0xd4d7df).into()
    } else {
        bt.text
    };
    let hint_col: Hsla = if is_dark {
        gpui::rgb(0x666a76).into()
    } else {
        bt.text_faint
    };

    let status_prefix: Option<AnyElement> = if matches!(status, ToolCallStatus::Running) {
        Some(transcript_running_dot(format!("{id}-spin"), surface.motion, bt))
    } else if matches!(status, ToolCallStatus::Failed) {
        Some(
            bicons::icon(glyph::X)
                .size(px(10.5))
                .flex_none()
                .text_color(bt.danger)
                .into_any_element(),
        )
    } else {
        None
    };

    let trailing_meta = range_part.or(lines_hint);
    let connector = if is_last { "└─" } else { "├─" };

    div()
        .id(id)
        .w_full()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .gap(px(6.0))
        .tooltip(move |window, cx| Tooltip::text(format!("Open {tooltip_path}"), window, cx))
        .on_click(on_click)
        .child(
            div()
                .flex_none()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .text_color(guide_col)
                .child(connector),
        )
        .when_some(status_prefix, |el, icon| el.child(icon))
        .child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .font_family(bt.font_mono.clone())
                .text_size(px(12.0))
                .line_height(px(18.0))
                .when_some(dir_part, |el, dir| {
                    el.child(div().min_w_0().text_color(dir_col).truncate().child(dir))
                })
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(file_col)
                        .child(file_part),
                ),
        )
        .when_some(trailing_meta, |el, hint| {
            el.child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.35))
                    .truncate()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0))
                    .text_color(hint_col)
                    .child(hint),
            )
        })
        .into_any_element()
}

fn tool_verb_and_target(
    name: &str,
    summary: &str,
    input: &str,
    meta: &ToolCallMetadata,
) -> (String, String) {
    let lower = name.to_lowercase();
    match meta.category {
        ToolCategory::Read => {
            let target = meta
                .file_path
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| summary.trim().to_string());
            ("Read".to_string(), target)
        }
        ToolCategory::Edit => {
            let verb = if lower.contains("write") || lower.contains("create") {
                "Write"
            } else {
                "Edit"
            };
            let target = meta
                .file_path
                .clone()
                .or_else(|| meta.inline_diff.as_ref().map(|d| d.path.clone()))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| summary.trim().to_string());
            (verb.to_string(), target)
        }
        ToolCategory::Bash => ("Bash".to_string(), extract_bash_command(summary, input)),
        ToolCategory::Search => {
            let verb = if lower.contains("glob") || lower.contains("find") {
                "Glob"
            } else {
                "Search"
            };
            (verb.to_string(), summary.trim().to_string())
        }
        ToolCategory::Web => ("Web".to_string(), summary.trim().to_string()),
        ToolCategory::Mcp => {
            let (server, tool) = parse_mcp_tool_parts(name);
            let verb = match server {
                Some(srv) => format!("MCP · {srv}"),
                None => "MCP".to_string(),
            };
            let target = if summary.trim().is_empty() {
                tool
            } else {
                format!("{tool} {}", summary.trim())
            };
            (verb, target)
        }
        ToolCategory::Subagent => {
            let verb = meta
                .subagent_role
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|r| format!("Agent · {r}"))
                .unwrap_or_else(|| "Agent".to_string());
            (verb, summary.trim().to_string())
        }
        ToolCategory::Plan => ("Plan".to_string(), summary.trim().to_string()),
        ToolCategory::Other => {
            let clean = name.trim();
            let verb = if clean.is_empty() {
                "Tool".to_string()
            } else {
                clean.to_string()
            };
            let trimmed_summary = summary.trim();
            let target = if trimmed_summary.is_empty()
                || trimmed_summary.eq_ignore_ascii_case(clean)
                || trimmed_summary.eq_ignore_ascii_case(&verb)
            {
                String::new()
            } else {
                trimmed_summary.to_string()
            };
            (verb, target)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tool_trace_row(
    item: &TranscriptItem,
    meta: &ToolCallMetadata,
    subagents: &[AgentSubagentSummary],
    cfg: &AgentHarnessSettings,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    copied_item_key: Option<u64>,
    artifact_cache: &HashMap<PathBuf, ArtifactLoadState>,
    artifact_source_view: &HashSet<Uuid>,
    cwd: &Path,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let TranscriptItem::ToolCall {
        id,
        call_id,
        name,
        summary,
        input,
        output,
        status,
        collapsed,
        duration_ms,
        ..
    } = item
    else {
        return div().into_any_element();
    };

    if let Some(artifact) = parse_artifact_tool_call(name, summary, input, output.as_deref()) {
        return render_inline_artifact_card(
            *id,
            &artifact,
            *status,
            duration_ms.or(meta.duration_ms),
            surface,
            palette,
            pane_key,
            copied_item_key,
            artifact_cache,
            artifact_source_view,
            cwd,
            bt,
            cx,
        );
    }

    let item_id = *id;
    let item_key = item_id.as_u64_pair().0;
    let scoped_key = pane_key.wrapping_mul(31) ^ item_key;
    let is_dark = bt.appearance.is_dark();
    let is_verbose = surface.tool_display_mode == AgentToolDisplayMode::Verbose;
    let is_compact_tools = surface.tool_display_mode == AgentToolDisplayMode::Compact;
    // In Verbose mode tools start expanded (`collapsed` defaults true, so invert like ThinkingVisibility::Expanded)
    let is_expanded = if is_verbose { *collapsed } else { !*collapsed };
    let positive_tone: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else if is_dark {
        gpui::rgb(0x5eb878).into()
    } else {
        bt.success
    };
    let add_stat_color: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else if is_dark {
        gpui::rgb(0x5eb878).into()
    } else {
        bt.diff_add
    };
    let del_stat_color: Hsla = if is_dark {
        gpui::rgb(0xf27983).into()
    } else {
        bt.diff_del
    };

    // Shell / Eval structured Tern card (unless Compact collapsed mode)
    if !is_compact_tools && is_shell_or_eval_tool(name, meta.category) {
        return render_tern_shell_card(
            item_id,
            name,
            summary,
            input,
            output.as_deref(),
            *status,
            is_expanded,
            duration_ms.or(meta.duration_ms),
            meta.exit_code,
            surface,
            palette,
            pane_key,
            copied_item_key,
            bt,
            cx,
        );
    }

    // Borderless single File Read row directly on canvas in TernInline & Compact modes when collapsed
    if matches!(
        surface.tool_display_mode,
        AgentToolDisplayMode::TernInline | AgentToolDisplayMode::Compact
    ) && meta.category == ToolCategory::Read
        && !is_expanded
    {
        let raw_path = meta
            .file_path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let s = summary.trim();
                (!s.is_empty()).then(|| s.to_string())
            })
            .unwrap_or_else(|| "file".to_string());
        let has_path = raw_path != "file";
        let open_path = raw_path.clone();
        let (dir_part, file_part, path_range) = split_display_file_path(&raw_path, None);
        let range_suffix = path_range
            .or_else(|| extract_read_line_range_from_input(input))
            .or_else(|| {
                format_read_search_preview(ToolCategory::Read, output.as_deref())
                    .map(|h| format!("  {h}"))
            });
        let dur_label = duration_ms.or(meta.duration_ms).map(format_duration_ms);
        let hover_bg = bt.element_hover;
        let row_group = SharedString::from(format!("agent-read-row-{pane_key}-{item_key}"));

        let icon_col = transcript_secondary(bt);
        let label_col = bt.text;
        let dir_col = icon_col;
        let range_col: Hsla = if is_dark {
            gpui::rgb(0x938d88).into()
        } else {
            bt.text_faint
        };
        let tooltip_path = raw_path.clone();

        let leading_icon: AnyElement = if matches!(status, ToolCallStatus::Running) {
            transcript_running_dot(
                format!("read-single-spin-{pane_key}-{item_key}"),
                surface.motion,
                bt,
            )
        } else if matches!(status, ToolCallStatus::Failed) {
            bicons::icon(glyph::X)
                .size(px(12.0))
                .flex_none()
                .text_color(bt.danger)
                .into_any_element()
        } else {
            bicons::icon(glyph::FileText)
                .size(px(12.5))
                .flex_none()
                .text_color(icon_col)
                .into_any_element()
        };

        return div()
            .id(("agent-single-read-hdr", scoped_key))
            .group(row_group.clone())
            .w_full()
            .px(px(6.0))
            .py(px(3.5))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_transcript_item(item_id);
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .child(leading_icon)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if matches!(status, ToolCallStatus::Failed) {
                                bt.danger
                            } else {
                                icon_col
                            })
                            .flex_none()
                            .child("Read"),
                    )
                    .child(
                        div()
                            .id(("agent-read-single", scoped_key))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .px(px(4.0))
                            .py(px(1.0))
                            .rounded(px(4.5))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| {
                                Tooltip::text(format!("Open {tooltip_path}"), window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if has_path {
                                    this.open_workspace_file(&open_path, cx);
                                } else {
                                    this.toggle_transcript_item(item_id);
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .font_family(bt.font_mono.clone())
                            .text_size(px(12.0))
                            .when_some(dir_part, |el, dir| {
                                el.child(div().text_color(dir_col).truncate().child(dir))
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(label_col)
                                    .child(file_part),
                            )
                            .when_some(range_suffix, |el, rng| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_color(range_col)
                                        .child(rng),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(dur_label, |el, dur| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(range_col)
                                .flex_none()
                                .child(dur),
                        )
                    })
                    .child(
                        div()
                            .opacity(0.0)
                            .group_hover(row_group, |s| s.opacity(1.0))
                            .child(
                                bicons::icon(glyph::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(range_col),
                            ),
                    ),
            )
            .into_any_element();
    }

    // Dedicated Subagent step (compact `Task N agents [background]` or structured card)
    if !is_compact_tools && meta.category == ToolCategory::Subagent {
        return render_subagent_tool_card(
            item_id,
            call_id.as_deref(),
            subagents,
            meta,
            summary,
            input,
            output.as_deref(),
            *status,
            is_expanded,
            duration_ms.or(meta.duration_ms),
            surface,
            palette,
            pane_key,
            bt,
            cx,
        );
    }

    // Dedicated MCP step (quiet single-line when finished & collapsed; structured card when active/expanded)
    if !is_compact_tools && meta.category == ToolCategory::Mcp {
        return render_mcp_tool_card(
            item_id,
            name,
            summary,
            input,
            output.as_deref(),
            *status,
            is_expanded,
            duration_ms.or(meta.duration_ms),
            surface,
            palette,
            pane_key,
            bt,
            cx,
        );
    }

    let hover_bg = bt.element_hover;
    let (verb, target) = tool_verb_and_target(name, summary, input, meta);
    let dur_label = duration_ms.or(meta.duration_ms).map(format_duration_ms);
    let file_path = meta
        .file_path
        .clone()
        .or_else(|| meta.inline_diff.as_ref().map(|d| d.path.clone()))
        .filter(|s| !s.trim().is_empty());

    let diff_stats = diff_stat_counts(meta, output.as_deref());
    let read_search_hint = format_read_search_preview(meta.category, output.as_deref());
    let has_details = meta.inline_diff.is_some()
        || output.as_deref().is_some_and(|s| !s.trim().is_empty())
        || !input.trim().is_empty();

    let secondary = transcript_secondary(bt);
    let status_icon: AnyElement = match status {
        ToolCallStatus::Running => transcript_running_dot(
            format!("tool-spin-{pane_key}-{item_key}"),
            surface.motion,
            bt,
        ),
        ToolCallStatus::Succeeded => bicons::icon(tool_category_glyph(meta.category, name))
            .size(px(12.0))
            .text_color(secondary)
            .into_any_element(),
        ToolCallStatus::Failed => bicons::icon(glyph::X)
            .size(px(12.0))
            .text_color(bt.danger)
            .into_any_element(),
    };

    let row_group = SharedString::from(format!("agent-tool-grp-{pane_key}-{item_key}"));
    let dir_col = secondary;
    let file_col = bt.text;
    let show_expanded_card = is_expanded && has_details;

    let target_el: Option<AnyElement> = if let Some(ref raw_path) = file_path {
        let (dir_part, file_part, range_part) = split_display_file_path(raw_path, Some(3));
        let open_path = raw_path.clone();
        let tooltip_path = raw_path.clone();
        Some(
            div()
                .id(("agent-tool-path", scoped_key))
                .min_w_0()
                .flex()
                .items_center()
                .px(px(4.0))
                .py(px(1.0))
                .rounded(px(4.5))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .tooltip(move |window, cx| {
                    Tooltip::text(format!("Open {tooltip_path}"), window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_workspace_file(&open_path, cx);
                    cx.stop_propagation();
                }))
                .font_family(bt.font_mono.clone())
                .text_size(px(if is_compact_tools { 11.5 } else { 12.0 }))
                .when_some(dir_part, |el, dir| {
                    el.child(div().text_color(dir_col).truncate().child(dir))
                })
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(file_col)
                        .child(file_part),
                )
                .when_some(range_part, |el, rng| {
                    el.child(div().flex_none().text_color(bt.text_faint).child(rng))
                })
                .into_any_element(),
        )
    } else if !target.trim().is_empty()
        && !target.trim().eq_ignore_ascii_case(&verb)
        && !target.trim().eq_ignore_ascii_case(name.trim())
    {
        Some(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(if is_compact_tools { 11.5 } else { 12.0 }))
                .text_color(secondary)
                .truncate()
                .min_w_0()
                .flex_1()
                .child(truncate_preview_chars(&target, 120))
                .into_any_element(),
        )
    } else {
        None
    };

    let matched_bg_worker_id: Option<String> = call_id.as_deref().and_then(|cid| {
        subagents
            .iter()
            .find(|w| {
                w.kind == AgentWorkerKind::BackgroundJob
                    && (w.id == cid || w.parent_tool_call_id.as_deref() == Some(cid))
            })
            .map(|w| w.id.clone())
    });
    let header_row = div()
        .id(("agent-tool-row", scoped_key))
        .group(row_group.clone())
        .w_full()
        .py(px(if is_compact_tools { 2.5 } else { 3.5 }))
        .px(px(6.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .when(has_details, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_transcript_item(item_id);
                    cx.notify();
                    cx.stop_propagation();
                }))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .size(px(14.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(status_icon),
                )
                .child(
                    div()
                        .text_size(px(if is_compact_tools { 12.0 } else { 12.5 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if matches!(status, ToolCallStatus::Failed) {
                            bt.danger
                        } else {
                            secondary
                        })
                        .flex_none()
                        .child(verb),
                )
                .when_some(target_el, |el, t| el.child(t)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .flex_none()
                .when_some(diff_stats, |el, (add, del)| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .when(add > 0, |d| {
                                d.child(div().text_color(add_stat_color).child(format!("+{add}")))
                            })
                            .when(del > 0, |d| {
                                d.child(
                                    div()
                                        .text_color(del_stat_color)
                                        .child(format!("\u{2212}{del}")),
                                )
                            }),
                    )
                })
                .when(diff_stats.is_none(), |el| {
                    el.when_some(read_search_hint.clone(), |inner, hint| {
                        inner.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(hint),
                        )
                    })
                })
                .when_some(meta.exit_code.filter(|&c| c != 0), |el, code| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.danger)
                            .child(format!("exit {code}")),
                    )
                })
                .when_some(matched_bg_worker_id.clone(), |el, wid| {
                    let accent_bg = bt.accent.opacity(0.14);
                    let accent_border = bt.accent.opacity(0.32);
                    el.child(
                        div()
                            .id(("agent-tool-inspect-bg", scoped_key))
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(palette.card_bg)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .cursor_pointer()
                            .hover(move |s| s.bg(accent_bg).border_color(accent_border))
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| {
                                Tooltip::text("Inspect background job output", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_inspect_worker(wid.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child("Inspect"),
                    )
                })
                .when_some(dur_label, |el, dur| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(dur),
                    )
                })
                .when(has_details, |el| {
                    el.child(
                        div()
                            .when(!is_expanded, |d| {
                                d.opacity(0.0).group_hover(row_group, |s| s.opacity(1.0))
                            })
                            .child(
                                bicons::icon(if is_expanded {
                                    glyph::ChevronDown
                                } else {
                                    glyph::ChevronRight
                                })
                                .size(px(11.0))
                                .text_color(bt.text_faint),
                            ),
                    )
                }),
        );

    if !show_expanded_card {
        return header_row.into_any_element();
    }

    let is_copied = copied_item_key == Some(item_key);
    let copy_payload = meta
        .inline_diff
        .as_ref()
        .map(|d| d.unified_diff.clone())
        .or_else(|| output.clone())
        .unwrap_or_else(|| input.clone());

    let mut body = div()
        .w_full()
        .pl(px(26.0))
        .pr(px(6.0))
        .py(px(4.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    if cfg.inline_tool_diffs
        && let Some(ref diff) = meta.inline_diff
    {
        body = body.child(render_inline_diff_preview(
            diff,
            scoped_key,
            140,
            false,
            surface,
            palette,
            bt,
        ));
    } else {
        if matches!(meta.category, ToolCategory::Bash) && !target.is_empty() {
            body = body.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(palette.terminal_well_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.5 * surface.code_font_scale))
                    .text_color(bt.text)
                    .child(format!("$ {target}")),
            );
        }
        if let Some(out_text) = truncate_tool_output(output.as_deref(), 4000) {
            body = body.child(
                div()
                    .id(("agent-tool-out", scoped_key))
                    .w_full()
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(palette.terminal_well_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0 * surface.code_font_scale))
                    .line_height(px(16.0 * surface.code_font_scale))
                    .text_color(bt.text_muted)
                    .child(out_text),
            );
        } else if !input.trim().is_empty() && !matches!(meta.category, ToolCategory::Bash) {
            body = body.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(palette.terminal_well_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0 * surface.code_font_scale))
                    .text_color(bt.text_muted)
                    .child(truncate_preview_chars(input, 600)),
            );
        }
    }

    if file_path.is_some() || !copy_payload.trim().is_empty() {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(file_path, |el, raw_path| {
                    el.child(
                        div()
                            .id(("agent-tool-open", scoped_key))
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_workspace_file(&raw_path, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::ExternalLink)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child("Open file"),
                            ),
                    )
                })
                .when(!copy_payload.trim().is_empty(), |el| {
                    el.child(
                        div()
                            .id(("agent-tool-copy", scoped_key))
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_transcript_text(
                                    item_key,
                                    copy_payload.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(if is_copied {
                                    glyph::Check
                                } else {
                                    glyph::Copy
                                })
                                .size(px(11.0))
                                .text_color(if is_copied {
                                    positive_tone
                                } else {
                                    bt.text_muted
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if is_copied {
                                        positive_tone
                                    } else {
                                        bt.text_muted
                                    })
                                    .child(if is_copied { "Copied" } else { "Copy" }),
                            ),
                    )
                }),
        );
    }

    div()
        .w_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header_row)
        .child(body)
        .into_any_element()
}

fn parse_subagent_task_header_info(input: &str) -> (usize, bool) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(input) else {
        return (1, false);
    };
    let is_bg = ["background", "run_in_background", "runInBackground", "async"]
        .iter()
        .any(|k| val.get(*k).and_then(serde_json::Value::as_bool) == Some(true));
    if let Some(tasks) = val.get("tasks").and_then(serde_json::Value::as_array)
        && !tasks.is_empty()
    {
        let any_task_bg = is_bg
            || tasks.iter().any(|t| {
                ["background", "run_in_background", "runInBackground", "async"]
                    .iter()
                    .any(|k| t.get(*k).and_then(serde_json::Value::as_bool) == Some(true))
            });
        return (tasks.len(), any_task_bg);
    }
    (1, is_bg)
}

fn worker_status_dot_color(status: ToolCallStatus, bt: &BezelTheme) -> Hsla {
    let is_dark = bt.appearance.is_dark();
    match status {
        ToolCallStatus::Running => {
            if is_dark {
                gpui::rgb(0xa78bfa).into()
            } else {
                gpui::rgb(0x7c3aed).into()
            }
        }
        ToolCallStatus::Succeeded => {
            if is_dark {
                gpui::rgb(0x5eb878).into()
            } else {
                bt.success
            }
        }
        ToolCallStatus::Failed => {
            if is_dark {
                gpui::rgb(0xf43f5e).into()
            } else {
                bt.danger
            }
        }
    }
}

fn format_worker_elapsed(ms: u64) -> String {
    let total_secs = ms / 1_000;
    if total_secs >= 3_600 {
        format!("{}h {}m", total_secs / 3_600, (total_secs % 3_600) / 60)
    } else if total_secs >= 60 {
        format!("{}m {}s", total_secs / 60, total_secs % 60)
    } else if ms >= 1_000 {
        format!("{total_secs}s")
    } else if ms > 0 {
        format!("{ms}ms")
    } else {
        "0s".to_string()
    }
}

const WORKER_BENTO_CARD_MIN_W_PX: f32 = 216.0;
const WORKER_DOCK_CARD_MIN_W_PX: f32 = 184.0;

fn worker_horizontal_scroll_content(
    id: (&'static str, u64),
    handle: &ScrollHandle,
    pan_vertical_wheel: bool,
) -> gpui::Stateful<gpui::Div> {
    let wheel_handle = handle.clone();
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .on_scroll(move |event, window, cx| {
            let max_x = wheel_handle.max_offset().x;
            if max_x <= px(0.5) {
                return;
            }
            let delta = event.delta.pixel_delta(window.line_height());
            let should_pan_from_y = delta.x.abs() < px(0.5)
                && delta.y.abs() > px(0.5)
                && (pan_vertical_wheel || event.modifiers.shift);
            if should_pan_from_y {
                let cur = wheel_handle.offset();
                let next_x = (cur.x + delta.y).clamp(-max_x, px(0.0));
                if (next_x - cur.x).abs() > px(0.25) {
                    wheel_handle.set_offset(point(next_x, cur.y));
                    window.refresh();
                    cx.stop_propagation();
                }
            }
        })
}

fn worker_horizontal_scroll_track() -> gpui::Div {
    div()
        .min_w_full()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_stretch()
}

fn worker_bento_cell_shell(cell_key: u64) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("agent-bento-worker", cell_key))
        .flex_grow(1.0)
        .flex_shrink_0()
        .flex_basis(px(WORKER_BENTO_CARD_MIN_W_PX))
        .min_w(px(WORKER_BENTO_CARD_MIN_W_PX))
        .px(px(13.0))
        .pt(px(10.0))
        .pb(px(12.0))
}

fn worker_dock_card_shell(cell_key: u64) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("agent-dock-worker", cell_key))
        .relative()
        .flex_grow(1.0)
        .flex_shrink_0()
        .flex_basis(px(WORKER_DOCK_CARD_MIN_W_PX))
        .min_w(px(WORKER_DOCK_CARD_MIN_W_PX))
        .px(px(10.0))
        .pt(px(7.0))
        .pb(px(9.0))
}

fn worker_stable_hash(pane_key: u64, salt: u64, worker_id: &str) -> u64 {
    let mut h = pane_key.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt;
    for b in worker_id.as_bytes() {
        h = h.wrapping_mul(0x100_0000_01B3) ^ u64::from(*b);
    }
    h
}

fn split_metric_headline_parts(headline: &str) -> Option<(&str, &str)> {
    let trimmed = headline.trim();
    let (prefix, val) = trimmed.rsplit_once(' ')?;
    let prefix = prefix.trim();
    let val = val.trim();
    if !prefix.is_empty() && val.chars().any(|c| c.is_ascii_digit()) {
        Some((prefix, val))
    } else {
        None
    }
}

fn split_tool_verb_and_rest(tool_line: &str) -> (&str, Option<&str>) {
    let trimmed = tool_line.trim();
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace) {
        let rest = rest.trim();
        if rest.is_empty() {
            (first, None)
        } else {
            (first, Some(rest))
        }
    } else {
        (trimmed, None)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_live_workers(
    workers: &[&AgentSubagentSummary],
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    now_ms: u64,
    bento_scroll_handle: &ScrollHandle,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;
    let purple_accent: Hsla = if is_dark {
        gpui::rgb(0x8b7cf6).into()
    } else {
        gpui::rgb(0x7c3aed).into()
    };
    let track_bg: Hsla = if is_dark {
        gpui::rgb(0x262834).into()
    } else {
        palette.border_subtle
    };

    let mut track = worker_horizontal_scroll_track();

    for (col_idx, worker) in workers.iter().enumerate() {
        let wid = worker.id.clone();
        let cell_key = worker_stable_hash(pane_key, 0xB307, &worker.id);
        let dot_color = worker_status_dot_color(worker.status, bt);
        let is_bg_job = worker.kind == AgentWorkerKind::BackgroundJob;
        let kind_glyph = if is_bg_job {
            glyph::Terminal
        } else {
            glyph::Sparkles
        };
        let kind_tone = if is_bg_job {
            tool_step_tone(ToolCategory::Bash, bt)
        } else {
            purple_accent
        };
        let display_name = worker.display_name().to_string();
        let subtitle: Option<String> = worker
            .label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|_| {
                let r = worker.role.trim();
                if !r.is_empty()
                    && !r.eq_ignore_ascii_case(&display_name)
                    && !r.eq_ignore_ascii_case("subagent")
                    && !r.eq_ignore_ascii_case("job")
                {
                    Some(r.to_string())
                } else {
                    None
                }
            });
        let elapsed_str = format_worker_elapsed(worker.effective_duration_ms(now_ms));

        let activity = worker_activity(worker);

        let mut cell = worker_bento_cell_shell(cell_key)
            .when(col_idx > 0, |d| {
                d.border_l_1().border_color(palette.border_subtle)
            })
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_inspect_worker(wid.clone(), cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w_full()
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
                            .flex_1()
                            .child(div().size(px(6.0)).rounded_full().flex_none().bg(dot_color))
                            .child(
                                bicons::icon(kind_glyph)
                                    .size(px(10.5))
                                    .flex_none()
                                    .text_color(kind_tone),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .min_w_0()
                                    .child(display_name),
                            )
                            .when_some(subtitle, |el, sub| {
                                el.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .truncate()
                                        .min_w_0()
                                        .child(sub),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(
                                worker.cost_usd.filter(|c| c.is_finite() && *c > 0.0),
                                |el, cost| {
                                    el.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_muted)
                                            .child(format_worker_cost_compact(cost)),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child(elapsed_str),
                            ),
                    ),
            );

        let progress = f32::from(worker.progress_pct.unwrap_or(0).min(100)) / 100.0;
        cell = cell
            .child(
                div()
                    .w_full()
                    .truncate()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0 * surface.code_font_scale))
                    .text_color(bt.text_muted)
                    .child(activity),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(dot_color)
                            .child(worker_status_label(worker)),
                    )
                    .when_some(worker.metric_headline.clone(), |d, metric| {
                        d.child(
                            div()
                                .truncate()
                                .min_w_0()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(metric),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(3.0))
                    .rounded_full()
                    .overflow_hidden()
                    .when(worker.progress_pct.is_some(), |d| {
                        d.bg(track_bg)
                            .child(div().h_full().w(gpui::relative(progress)).bg(dot_color))
                    }),
            );
        track = track.child(cell);
    }

    let bento_scroll_content = worker_horizontal_scroll_content(
        ("agent-bento-workers-strip", pane_key),
        bento_scroll_handle,
        true,
    )
    .child(track);

    div()
        .w_full()
        .rounded(px(12.0))
        .bg(palette.card_bg)
        .border_1()
        .border_color(palette.border_subtle)
        .overflow_hidden()
        .child(
            scroll::Viewport::new(
                format!("agent-bento-vp-{pane_key}"),
                bento_scroll_content,
                Axis::Horizontal,
            )
            .track_scroll(bento_scroll_handle),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_docked_worker_switcher(
    workers: &[AgentSubagentSummary],
    inspected_worker_id: Option<&str>,
    parent_model: Option<&str>,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    now_ms: u64,
    dock_scroll_handle: &ScrollHandle,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;
    let purple_accent: Hsla = if is_dark {
        gpui::rgb(0x8b7cf6).into()
    } else {
        gpui::rgb(0x7c3aed).into()
    };
    let failed_color: Hsla = if is_dark {
        gpui::rgb(0xf43f5e).into()
    } else {
        bt.danger
    };
    let output_badge_bg: Hsla = if is_dark {
        gpui::rgb(0x23252e).into()
    } else {
        bt.surface_card
    };

    let mut strip_track = worker_horizontal_scroll_track();

    for (idx, worker) in workers.iter().enumerate() {
        let wid = worker.id.clone();
        let is_active = inspected_worker_id == Some(worker.id.as_str());
        let cell_key = worker_stable_hash(pane_key, 0xD0CC, &worker.id);
        let dot_color = worker_status_dot_color(worker.status, bt);
        let badge = format_worker_elapsed(worker.effective_duration_ms(now_ms));
        let display_name = worker.display_name().to_string();

        let latest_output_line = worker
            .output_log
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty());

        // Row 2: active tool while running, else metric/latest output snippet, else quiet status
        let row2: AnyElement = if worker.status == ToolCallStatus::Running
            && let Some(ref tool_line) = worker.current_tool
        {
            let (tool_verb, tool_rest) = split_tool_verb_and_rest(tool_line);
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .flex_none()
                        .child(capitalize_tool_verb(tool_verb)),
                )
                .when_some(tool_rest, |el, rest| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .truncate()
                            .min_w_0()
                            .flex_1()
                            .child(rest.to_string()),
                    )
                })
                .when(worker.current_tool_failed, |el| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(failed_color)
                            .flex_none()
                            .child("failed"),
                    )
                })
                .into_any_element()
        } else if let Some(ref mh) = worker.metric_headline {
            let short_mh = split_metric_headline_parts(mh)
                .map(|(_, v)| v.to_string())
                .unwrap_or_else(|| mh.clone());
            div()
                .w_full()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(bt.text)
                .truncate()
                .child(short_mh)
                .into_any_element()
        } else if let Some(out_line) = latest_output_line {
            div()
                .w_full()
                .text_size(px(11.0))
                .text_color(bt.text_muted)
                .truncate()
                .child(truncate_preview_chars(
                    &strip_inline_markdown_preview(out_line),
                    42,
                ))
                .into_any_element()
        } else if worker.kind == AgentWorkerKind::BackgroundJob
            && let Some(prev) = worker
                .preview
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            div()
                .w_full()
                .text_size(px(11.0))
                .text_color(bt.text_muted)
                .truncate()
                .child(truncate_preview_chars(prev, 42))
                .into_any_element()
        } else {
            let status_txt = match worker.status {
                ToolCallStatus::Running => "Thinking…",
                ToolCallStatus::Succeeded => "Done",
                ToolCallStatus::Failed => "Failed",
            };
            div()
                .w_full()
                .text_size(px(11.0))
                .when(worker.status == ToolCallStatus::Running, |el| el.italic())
                .text_color(if worker.status == ToolCallStatus::Failed {
                    failed_color
                } else {
                    bt.text_faint
                })
                .truncate()
                .child(status_txt)
                .into_any_element()
        };

        // Row 3: `Output` + shell runtime for BackgroundJob; model + cost + context % for Subagents.
        let is_bg_job = worker.kind == AgentWorkerKind::BackgroundJob;
        let dock_kind_glyph = if is_bg_job {
            glyph::Terminal
        } else {
            glyph::Sparkles
        };
        let dock_kind_tone = if is_bg_job {
            tool_step_tone(ToolCategory::Bash, bt)
        } else {
            purple_accent
        };
        let row3_left: AnyElement = if is_bg_job {
            let job_tag = worker.pid.map(|pid| format!("PID {pid}")).unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .min_w_0()
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(output_badge_bg)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.0))
                        .text_color(bt.text_muted)
                        .child(worker_status_label(worker)),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.0))
                        .text_color(bt.text_faint)
                        .truncate()
                        .child(job_tag),
                )
                .into_any_element()
        } else {
            let left_meta = worker
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| parent_model.map(str::trim).filter(|s| !s.is_empty()))
                .or_else(|| {
                    let r = worker.role.trim();
                    (!r.is_empty() && !r.eq_ignore_ascii_case("task")).then_some(r)
                })
                .unwrap_or("subagent")
                .to_string();
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(10.5))
                .text_color(bt.text_faint)
                .truncate()
                .min_w_0()
                .flex_1()
                .child(format!("{} · {left_meta}", worker_status_label(worker)))
                .into_any_element()
        };

        let card = worker_dock_card_shell(cell_key)
            .when(idx > 0, |d| {
                d.border_l_1().border_color(palette.border_subtle)
            })
            .when(is_active, |d| d.bg(purple_accent.opacity(0.14)))
            .when(!is_active, |d| d.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(3.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_inspect_worker(wid.clone(), cx);
                cx.stop_propagation();
            }))
            .when(is_active, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(purple_accent),
                )
            })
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
                            .gap(px(5.0))
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(dot_color),
                            )
                            .child(
                                bicons::icon(dock_kind_glyph)
                                    .size(px(10.0))
                                    .flex_none()
                                    .text_color(dock_kind_tone),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .min_w_0()
                                    .child(display_name),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(badge),
                    ),
            )
            .child(row2)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(row3_left)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when_some(
                                worker.cost_usd.filter(|c| c.is_finite()),
                                |el, cost| {
                                    el.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(if cost > 0.0 {
                                                bt.text_muted
                                            } else {
                                                bt.text_faint
                                            })
                                            .child(format_worker_cost_compact(cost)),
                                    )
                                },
                            )
                            .when_some(worker.context_pct, |el, pct| {
                                el.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(format!("{pct}%")),
                                )
                            }),
                    ),
            );

        strip_track = strip_track.child(card);
    }

    let strip_scroll_content = worker_horizontal_scroll_content(
        ("agent-dock-workers-strip", pane_key),
        dock_scroll_handle,
        true,
    )
    .child(strip_track);

    div()
        .w_full()
        .rounded(px(12.0))
        .bg(palette.card_bg)
        .border_1()
        .border_color(palette.border_subtle)
        .overflow_hidden()
        .flex()
        .items_stretch()
        .child(
            div().flex_1().min_w_0().child(
                scroll::Viewport::new(
                    format!("agent-dock-vp-{pane_key}"),
                    strip_scroll_content,
                    Axis::Horizontal,
                )
                .track_scroll(dock_scroll_handle),
            ),
        )
        .into_any_element()
}

fn capitalize_tool_verb(verb: &str) -> String {
    let lower = verb.trim().to_ascii_lowercase();
    match lower.as_str() {
        "bash" | "sh" | "zsh" | "shell" | "run_command" => "Bash".to_string(),
        "python" | "python3" => "Python".to_string(),
        "read" | "read_file" | "view_file" | "view" => "Read".to_string(),
        "edit" | "edit_file" | "multiedit" | "multi_edit" | "apply_patch" => "Edit".to_string(),
        "write" | "write_file" | "create_file" => "Write".to_string(),
        "grep" | "grep_search" | "ripgrep" | "rg" | "search" => "Search".to_string(),
        "glob" | "find" | "find_files" | "find_by_name" => "Find".to_string(),
        "web_search" | "websearch" | "web_fetch" | "webfetch" | "fetch" => "Web".to_string(),
        _ => {
            let trimmed = verb.trim();
            let mut chars = trimmed.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::with_capacity(trimmed.len());
                    out.extend(first.to_uppercase());
                    out.push_str(chars.as_str());
                    out
                }
                None => "Tool".to_string(),
            }
        }
    }
}

fn worker_item_uuid(worker_id: &str, salt: u64) -> Uuid {
    Uuid::from_u64_pair(
        worker_stable_hash(0x5A6E, salt, worker_id),
        worker_stable_hash(0xA9E7, salt ^ 0x9E37_79B9_7F4A_7C15, worker_id),
    )
}

/// Converts a subagent worker summary into a real `AgentTranscriptState` with stable
/// deterministic item UUIDs so clicked-in subagents render through the exact same
/// `group_transcript_entries_with_surface` + `render_transcript_item` pipeline as MAIN.
fn build_subagent_transcript_snapshot(worker: &AgentSubagentSummary) -> AgentTranscriptState {
    let is_running = worker.status == ToolCallStatus::Running;
    let mut items: Vec<TranscriptItem> = Vec::new();

    if let Some(prompt) = worker
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        items.push(TranscriptItem::UserPrompt {
            id: worker_item_uuid(&worker.id, 0x1000),
            text: prompt.to_string(),
            timestamp_ms: worker.started_ms,
            attachments: Vec::new(),
        });
    }

    let thinking_trimmed = worker.thinking_text.trim();
    if !thinking_trimmed.is_empty() {
        items.push(TranscriptItem::Thinking {
            id: worker_item_uuid(&worker.id, 0x2000),
            text: thinking_trimmed.to_string(),
            collapsed: !is_running || !worker.output_log.trim().is_empty(),
            started_ms: worker.started_ms,
            duration_ms: worker.duration_ms,
        });
    }

    let mut effective_steps: Vec<AgentWorkerStep> = worker.steps.clone();
    if effective_steps.is_empty()
        && let Some(ref ct) = worker.current_tool
        && !ct.trim().is_empty()
    {
        let (verb, rest) = split_tool_verb_and_rest(ct);
        effective_steps.push(AgentWorkerStep {
            call_id: None,
            label: verb.to_string(),
            status: if worker.current_tool_failed {
                ToolCallStatus::Failed
            } else if is_running {
                ToolCallStatus::Running
            } else {
                ToolCallStatus::Succeeded
            },
            detail: rest.map(str::to_string),
            timestamp_ms: worker.started_ms,
        });
    }

    for (step_idx, step) in effective_steps.into_iter().enumerate() {
        let (tool_verb, rest_in_label) = split_tool_verb_and_rest(&step.label);
        let detail_str = step
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(rest_in_label)
            .unwrap_or(step.label.as_str());
        items.push(TranscriptItem::ToolCall {
            id: worker_item_uuid(
                &worker.id,
                step.call_id.as_deref().map_or(0x3000 + step_idx as u64, |call| {
                    worker_stable_hash(0x3000, 0x57E0, call)
                }),
            ),
            call_id: step.call_id.clone(),
            name: tool_verb.to_string(),
            summary: detail_str.to_string(),
            input: detail_str.to_string(),
            output: None,
            status: step.status,
            collapsed: true,
            started_ms: step.timestamp_ms,
            duration_ms: None,
        });
    }

    if !worker.output_log.trim().is_empty() {
        items.push(TranscriptItem::AssistantText {
            id: worker_item_uuid(&worker.id, 0x4000),
            text: worker.output_log.clone(),
        });
    }

    AgentTranscriptState {
        status: if is_running {
            AgentRunStatus::Running
        } else {
            AgentRunStatus::Idle
        },
        model_name: worker.model.clone(),
        active_model: worker.model.clone(),
        run_started_ms: Some(worker.started_ms),
        items,
        ..AgentTranscriptState::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_worker_inspector_view(
    worker: &AgentSubagentSummary,
    compact: bool,
    cfg: &AgentHarnessSettings,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    backend: AgentBackend,
    auto_fold: bool,
    all_tools_expanded: bool,
    expanded_fold_groups: &HashSet<Uuid>,
    worker_item_toggles: &HashSet<Uuid>,
    effective_thinking_vis: ThinkingVisibility,
    artifact_cache: &HashMap<PathBuf, ArtifactLoadState>,
    artifact_source_view: &HashSet<Uuid>,
    cwd: &Path,
    col_max_w: Option<f32>,
    transcript_px: f32,
    pane_key: u64,
    copied_item_key: Option<u64>,
    now_ms: u64,
    worker_scroll_handle: &ScrollHandle,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;
    let main_hover_bg = bt.accent.opacity(0.14);
    let main_hover_border = bt.accent.opacity(0.36);
    let dot_color = worker_status_dot_color(worker.status, bt);
    let purple_accent: Hsla = if is_dark {
        gpui::rgb(0x8b7cf6).into()
    } else {
        gpui::rgb(0x7c3aed).into()
    };
    let positive_tone: Hsla = if is_dark {
        gpui::rgb(0x5eb878).into()
    } else {
        bt.success
    };
    let failed_tone: Hsla = if is_dark {
        gpui::rgb(0xf43f5e).into()
    } else {
        bt.danger
    };
    let track_bg: Hsla = if is_dark {
        gpui::rgb(0x262834).into()
    } else {
        palette.border_subtle
    };
    let kind_label = match worker.kind {
        AgentWorkerKind::Subagent => "Subagent",
        AgentWorkerKind::BackgroundJob => "Background Job",
    };
    let kind_tone: Hsla = match worker.kind {
        AgentWorkerKind::Subagent => tool_step_tone(ToolCategory::Subagent, bt),
        AgentWorkerKind::BackgroundJob => tool_step_tone(ToolCategory::Bash, bt),
    };
    let elapsed_label = format_worker_elapsed(worker.effective_duration_ms(now_ms));
    let copy_key = worker_stable_hash(pane_key, 0xC091, &worker.id);
    let is_copied = copied_item_key == Some(copy_key);
    let copy_payload = if !worker.output_log.trim().is_empty() {
        worker.output_log.clone()
    } else if let Some(cmd) = effective_bg_job_command(worker) {
        cmd.to_string()
    } else {
        String::new()
    };
    let has_copyable = !copy_payload.trim().is_empty();

    // Clean, quiet 36px session top strip matching `palette.root_bg`
    let top_header = div()
        .w_full()
        .h(px(36.0))
        .flex_none()
        .border_b_1()
        .border_color(palette.border_subtle)
        .bg(palette.root_bg)
        .px(px(transcript_px))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w_full()
                .when_some(col_max_w, |d, w| d.max_w(px(w)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .id(("agent-worker-back-main", pane_key))
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(palette.card_bg)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| s.bg(main_hover_bg).border_color(main_hover_border))
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .flex_none()
                                .tooltip(|window, cx| {
                                    Tooltip::text("Back to Main Session (Esc)", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.return_to_main_thread(cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::ArrowLeft)
                                        .size(px(11.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Main"),
                                ),
                        )
                        .child(div().size(px(7.5)).rounded_full().flex_none().bg(dot_color))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .truncate()
                                .min_w_0()
                                .child(worker.display_name().to_string()),
                        )
                        .when(!compact, |d| {
                            d.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(kind_tone.opacity(0.14))
                                    .flex_none()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(kind_tone)
                                    .child(kind_label),
                            )
                        })
                        .when_some(worker.model.clone().filter(|_| !compact), |el, model| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .truncate()
                                    .child(model),
                            )
                        })
                        .when_some(worker.context_pct.filter(|_| !compact), |el, pct| {
                            el.child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(format!("{pct}%")),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(!compact && worker.cost_usd.is_some(), |el| {
                            let w_cost = worker.cost_usd.unwrap_or(0.0);
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(if w_cost > 0.0 {
                                        bt.text_muted
                                    } else {
                                        bt.text_faint
                                    })
                                    .child(format_worker_cost_compact(w_cost)),
                            )
                        })
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(elapsed_label.clone()),
                        )
                        .when(has_copyable, |el| {
                            let payload_for_copy = copy_payload.clone();
                            el.child(
                                div()
                                    .id(("agent-worker-copy", copy_key))
                                    .h(px(24.0))
                                    .px(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(palette.card_bg)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .tooltip(|window, cx| Tooltip::text("Copy output", window, cx))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_transcript_text(
                                            copy_key,
                                            payload_for_copy.clone(),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(if is_copied {
                                            glyph::Check
                                        } else {
                                            glyph::Copy
                                        })
                                        .size(px(11.0))
                                        .text_color(
                                            if is_copied {
                                                positive_tone
                                            } else {
                                                bt.text_muted
                                            },
                                        ),
                                    )
                                    .when(!compact, |d| {
                                        d.child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(bt.text_muted)
                                                .child(if is_copied { "Copied" } else { "Copy" }),
                                        )
                                    }),
                            )
                        }),
                ),
        );

    let mut sections = worker_inspector_sections_container(col_max_w);

    let is_worker_running = worker.status == ToolCallStatus::Running;
    let code_scale = surface.code_font_scale.clamp(0.85, 1.25);

    if worker.kind == AgentWorkerKind::Subagent {
        // ── Identical Main-Agent Transcript Pipeline for Subagents ────────
        let mut sub_snap = build_subagent_transcript_snapshot(worker);
        for item in &mut sub_snap.items {
            if worker_item_toggles.contains(&item.id())
                && let TranscriptItem::ToolCall { collapsed, .. }
                    | TranscriptItem::Thinking { collapsed, .. } = item
            {
                *collapsed = !*collapsed;
            }
        }
        let hide_tool_activity = surface.tool_display_mode == AgentToolDisplayMode::Hidden;
        let render_entries = group_transcript_entries_with_surface(
            &sub_snap,
            auto_fold,
            all_tools_expanded,
            expanded_fold_groups,
            effective_thinking_vis,
            surface.group_file_reads,
            surface.tool_display_mode,
        );
        let sub_last_idx = sub_snap.items.len().saturating_sub(1);
        let sub_last_assistant_idx = sub_snap
            .items
            .iter()
            .enumerate()
            .rposition(|(idx, item)| {
                matches!(item, TranscriptItem::AssistantText { .. })
                    && !should_skip_empty_assistant_item(
                        item,
                        is_worker_running && idx == sub_last_idx,
                    )
            });

        let mut item_nodes: Vec<AnyElement> = Vec::with_capacity(render_entries.len() + 2);
        let mut prev_row_kind: Option<TranscriptRowKind> = None;

        for entry in render_entries {
            let row_kind = match &entry {
                TranscriptRenderEntry::GroupedFileReads { .. }
                | TranscriptRenderEntry::FoldedToolRun { .. } => TranscriptRowKind::Tool,
                TranscriptRenderEntry::Single(idx) => match sub_snap.items.get(*idx) {
                    Some(TranscriptItem::UserPrompt { .. }) => TranscriptRowKind::UserPrompt,
                    Some(TranscriptItem::ToolCall { .. }) => TranscriptRowKind::Tool,
                    _ => TranscriptRowKind::ProseOrOther,
                },
            };

            let node: Option<AnyElement> = match entry {
                TranscriptRenderEntry::Single(idx) => sub_snap.items.get(idx).and_then(|item| {
                    if hide_tool_activity && matches!(item, TranscriptItem::ToolCall { .. }) {
                        return None;
                    }
                    let is_tail_streaming = is_worker_running && idx == sub_last_idx;
                    if should_skip_empty_assistant_item(item, is_tail_streaming) {
                        return None;
                    }
                    let flags = TranscriptItemFlags {
                        is_streaming: is_tail_streaming,
                        is_search_match: false,
                        is_active_search_match: false,
                        is_last_assistant: sub_last_assistant_idx == Some(idx),
                    };
                    Some(render_transcript_item(
                        item,
                        &sub_snap,
                        cfg,
                        surface,
                        palette,
                        backend,
                        pane_key,
                        flags,
                        copied_item_key,
                        artifact_cache,
                        artifact_source_view,
                        cwd,
                        now_ms,
                        bt,
                        cx,
                    ))
                }),
                TranscriptRenderEntry::GroupedFileReads {
                    group_key,
                    indices,
                    total_duration_ms,
                    expanded,
                } => (!hide_tool_activity).then(|| {
                    if expanded {
                        let children: Vec<AnyElement> = indices
                            .iter()
                            .filter_map(|&idx| {
                                let item = sub_snap.items.get(idx)?;
                                let flags = TranscriptItemFlags {
                                    is_streaming: is_worker_running && idx == sub_last_idx,
                                    is_search_match: false,
                                    is_active_search_match: false,
                                    is_last_assistant: false,
                                };
                                Some(render_transcript_item(
                                    item,
                                    &sub_snap,
                                    cfg,
                                    surface,
                                    palette,
                                    backend,
                                    pane_key,
                                    flags,
                                    copied_item_key,
                                    artifact_cache,
                                    artifact_source_view,
                                    cwd,
                                    now_ms,
                                    bt,
                                    cx,
                                ))
                            })
                            .collect();
                        render_expanded_read_group_with_children(
                            group_key,
                            indices.len(),
                            total_duration_ms,
                            children,
                            palette,
                            pane_key,
                            bt,
                            cx,
                        )
                    } else {
                        render_grouped_file_reads_row(
                            group_key,
                            &indices,
                            &sub_snap,
                            total_duration_ms,
                            surface,
                            palette,
                            pane_key,
                            bt,
                            cx,
                        )
                    }
                }),
                TranscriptRenderEntry::FoldedToolRun {
                    group_key,
                    indices,
                    category_counts,
                    total_duration_ms,
                    expanded,
                } => (!hide_tool_activity).then(|| {
                    let header = render_folded_tool_run_row(
                        group_key,
                        indices.len(),
                        &category_counts,
                        total_duration_ms,
                        expanded,
                        surface,
                        pane_key,
                        bt,
                        cx,
                    );
                    if !expanded {
                        header
                    } else {
                        let children: Vec<AnyElement> = indices
                            .iter()
                            .filter_map(|&idx| {
                                let item = sub_snap.items.get(idx)?;
                                let flags = TranscriptItemFlags {
                                    is_streaming: is_worker_running && idx == sub_last_idx,
                                    is_search_match: false,
                                    is_active_search_match: false,
                                    is_last_assistant: false,
                                };
                                Some(render_transcript_item(
                                    item,
                                    &sub_snap,
                                    cfg,
                                    surface,
                                    palette,
                                    backend,
                                    pane_key,
                                    flags,
                                    copied_item_key,
                                    artifact_cache,
                                    artifact_source_view,
                                    cwd,
                                    now_ms,
                                    bt,
                                    cx,
                                ))
                            })
                            .collect();
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(header)
                            .child(
                                div()
                                    .w_full()
                                    .pl(px(14.0))
                                    .ml(px(9.0))
                                    .border_l_1()
                                    .border_color(palette.border_subtle)
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .children(children),
                            )
                            .into_any_element()
                    }
                }),
            };

            if let Some(el) = node {
                let top_gap = prev_row_kind
                    .map(|prev| transcript_row_gap_px(prev, row_kind, surface.density))
                    .unwrap_or(0.0);
                item_nodes.push(
                    div()
                        .w_full()
                        .when(top_gap > 0.5, |d| d.mt(px(top_gap)))
                        .child(el)
                        .into_any_element(),
                );
                prev_row_kind = Some(row_kind);
            }
        }

        // Whisper-quiet streaming indicator matching MAIN when subagent is working
        let tail_already_spinning = sub_snap.items.last().is_some_and(|item| {
            matches!(
                item,
                TranscriptItem::Thinking { .. }
                    | TranscriptItem::ToolCall {
                        status: ToolCallStatus::Running,
                        ..
                    }
            )
        });
        if is_worker_running && !tail_already_spinning && worker.current_tool.is_none() {
            let painter = Painter::of(cx);
            let activity_label = if let Some(ref ct) = worker.current_tool {
                let (verb, _) = split_tool_verb_and_rest(ct);
                format!("Running {}…", capitalize_tool_verb(verb))
            } else {
                "Working…".to_string()
            };
            let tail_mt = prev_row_kind
                .map(|prev| {
                    transcript_row_gap_px(prev, TranscriptRowKind::ProseOrOther, surface.density)
                })
                .unwrap_or(0.0);
            item_nodes.push(
                div()
                    .w_full()
                    .when(tail_mt > 0.5, |d| d.mt(px(tail_mt)))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(4.0))
                    .child(render_activity_indicator(
                        format!("subagent-working-spin-{pane_key}"),
                        surface.motion,
                        &painter,
                        bt,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .child(activity_label),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_faint)
                            .child(elapsed_label),
                    )
                    .into_any_element(),
            );
        } else if !is_worker_running && sub_snap.items.is_empty() {
            item_nodes.push(
                div()
                    .w_full()
                    .flex_none()
                    .italic()
                    .text_size(px(12.5))
                    .text_color(if worker.status == ToolCallStatus::Failed {
                        failed_tone
                    } else {
                        bt.text_faint
                    })
                    .child(if worker.status == ToolCallStatus::Failed {
                        "Subagent exited with an error and no output."
                    } else {
                        "Subagent completed with no output."
                    })
                    .into_any_element(),
            );
        }

        sections = sections.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(item_nodes),
        );
    } else {
        // ── Background Shell / Process Job Inspector ──────────────────────
        let status_label = match worker.status {
            ToolCallStatus::Running => "Running",
            ToolCallStatus::Succeeded => "Succeeded",
            ToolCallStatus::Failed => "Failed",
        };
        let status_tone: Hsla = match worker.status {
            ToolCallStatus::Running => dot_color,
            ToolCallStatus::Succeeded => positive_tone,
            ToolCallStatus::Failed => failed_tone,
        };

        // 0. Always-visible job status & metadata strip (Status, Job ID, PID, Exit Code, Size, Log)
        let mut meta_strip = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(status_tone.opacity(0.14))
                    .border_1()
                    .border_color(status_tone.opacity(0.32))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().size(px(6.0)).rounded_full().bg(status_tone))
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(status_tone)
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_muted)
                    .child(worker.id.clone()),
            );

        if let Some(pid) = worker.pid {
            meta_strip = meta_strip.child(
                div()
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_faint)
                    .child(format!("pid {pid}")),
            );
        }
        if let Some(code) = worker.exit_code {
            let exit_tone = if code == 0 {
                positive_tone
            } else {
                failed_tone
            };
            meta_strip = meta_strip.child(
                div()
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(exit_tone.opacity(0.12))
                    .border_1()
                    .border_color(exit_tone.opacity(0.28))
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(exit_tone)
                    .child(format!("exit {code}")),
            );
        }
        if let Some(bytes) = worker.bytes_written.filter(|&b| b > 0) {
            meta_strip = meta_strip.child(
                div()
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_faint)
                    .child(format_compact_byte_count(bytes)),
            );
        }
        if let Some(ref log_path) = worker.log_path {
            let open_log = log_path.clone();
            let tip_log = log_path.clone();
            let log_key = worker_stable_hash(pane_key, 0x109F, &worker.id);
            meta_strip = meta_strip.child(
                div()
                    .id(("agent-worker-open-log", log_key))
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .tooltip(move |window, cx| Tooltip::text(format!("Open {tip_log}"), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_workspace_file(&open_log, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::FileText)
                            .size(px(10.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .child("Open log"),
                    ),
            );
        }
        sections = sections.child(meta_strip);

        // 1. Command card (syntax-highlighted bash; falls back to label if prompt wasn't populated)
        if let Some(cmd) = effective_bg_job_command(worker) {
            sections = sections.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .child("Command"),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex_none()
                            .rounded(px(10.0))
                            .bg(palette.terminal_well_bg)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .overflow_hidden()
                            .px(px(12.0))
                            .py(px(10.0))
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5 * code_scale))
                            .line_height(px(17.0 * code_scale))
                            .text_color(bt.text)
                            .child(render_highlighted_code_block(
                                cmd,
                                "bash",
                                surface.shell_syntax_highlight,
                                !surface.colorful_markdown,
                                bt,
                            )),
                    ),
            );
        }

        // 2. Metric / Progress card when present
        if worker.metric_headline.is_some() || worker.progress_pct.is_some() {
            let mut prog_card = div()
                .w_full()
                .min_w_0()
                .flex_none()
                .rounded(px(10.0))
                .bg(palette.card_bg)
                .border_1()
                .border_color(palette.border_subtle)
                .px(px(13.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .gap(px(7.0));

            let top_row = div()
                .w_full()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(8.0))
                .child(if let Some(ref mh) = worker.metric_headline {
                    if let Some((prefix, val)) = split_metric_headline_parts(mh) {
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(bt.text_muted)
                                    .child(prefix.to_string()),
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child(val.to_string()),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child(mh.clone())
                            .into_any_element()
                    }
                } else {
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text_muted)
                        .child("Progress")
                        .into_any_element()
                })
                .when_some(worker.progress_pct, |el, pct| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .child(format!("{pct}%")),
                    )
                });

            prog_card = prog_card.child(top_row);

            if let Some(pct) = worker.progress_pct {
                let ratio = (f32::from(pct.min(100)) / 100.0).clamp(0.03, 1.0);
                prog_card = prog_card.child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(track_bg)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(ratio))
                                .rounded_full()
                                .bg(purple_accent),
                        ),
                );
            }

            sections = sections.child(prog_card);
        }

        // 3. Live Monospace Output Terminal Well (strictly `worker.output_log`, never repeating prompt)
        let output_line_count = if worker.output_log.trim().is_empty() {
            0
        } else {
            worker.output_log.lines().count()
        };
        let output_title = job_output_title(is_worker_running, output_line_count);
        let output_body: AnyElement = if !worker.output_log.trim().is_empty() {
            div()
                .w_full()
                .min_w_0()
                .px(px(12.0))
                .py(px(10.0))
                .bg(palette.terminal_well_bg)
                .font_family(bt.font_mono.clone())
                .text_size(px(11.5 * code_scale))
                .line_height(px(17.0 * code_scale))
                .text_color(bt.text_muted)
                .child(worker.output_log.clone())
                .into_any_element()
        } else {
            let meaningful_preview = worker
                .preview
                .as_deref()
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && !s.eq_ignore_ascii_case("running")
                        && !s.eq_ignore_ascii_case("bg_run")
                        && effective_bg_job_command(worker)
                            .is_none_or(|cmd| !cmd.trim().eq_ignore_ascii_case(s))
                });
            let empty_msg = if is_worker_running {
                if let Some(prev) = meaningful_preview {
                    format!("{prev} · Waiting for output…")
                } else {
                    "Waiting for output…".to_string()
                }
            } else if let Some(prev) = meaningful_preview {
                prev.to_string()
            } else {
                "No output captured.".to_string()
            };
            div()
                .w_full()
                .min_w_0()
                .px(px(12.0))
                .py(px(14.0))
                .bg(palette.terminal_well_bg)
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child(empty_msg)
                .into_any_element()
        };

        sections = sections.child(
            div()
                .w_full()
                .min_w_0()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .child(output_title),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_none()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(palette.border_subtle)
                        .overflow_hidden()
                        .child(output_body),
                ),
        );
    }

    let scroll_body = worker_inspector_scroll_body(pane_key, transcript_px).child(sections);

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(top_header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        format!("agent-worker-vp-{pane_key}"),
                        scroll_body,
                        Axis::Vertical,
                    )
                    .fill()
                    .track_scroll(worker_scroll_handle),
                ),
        )
        .into_any_element()
}

fn effective_bg_job_command(worker: &AgentSubagentSummary) -> Option<&str> {
    if let Some(prompt) = worker
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(prompt);
    }
    worker
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(worker.id.trim()))
}

fn format_compact_byte_count(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn worker_inspector_sections_container(col_max_w: Option<f32>) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .when_some(col_max_w, |d, w| d.max_w(px(w)))
        .flex()
        .flex_col()
        .gap(px(14.0))
}

fn worker_inspector_scroll_body(pane_key: u64, transcript_px: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("agent-worker-inspector-scroll", pane_key))
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .px(px(transcript_px))
        .pt(px(18.0))
        .pb(px(32.0))
}

#[allow(clippy::too_many_arguments)]
fn render_subagent_tool_card(
    item_id: Uuid,
    call_id: Option<&str>,
    subagents: &[AgentSubagentSummary],
    meta: &ToolCallMetadata,
    summary: &str,
    input: &str,
    output: Option<&str>,
    status: ToolCallStatus,
    is_expanded: bool,
    duration_ms: Option<u64>,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let item_key = item_id.as_u64_pair().0;
    let scoped_key = pane_key.wrapping_mul(31) ^ item_key;
    let hover_bg = bt.element_hover;
    let painter = Painter::of(cx);
    let step_tone = tool_step_tone(ToolCategory::Subagent, bt);
    let (task_count, is_bg_task) = parse_subagent_task_header_info(input);
    let matched_worker_id: Option<String> = call_id.and_then(|cid| {
        subagents
            .iter()
            .find(|w| w.id == cid || w.parent_tool_call_id.as_deref() == Some(cid))
            .map(|w| w.id.clone())
    });
    let role_opt = meta
        .subagent_role
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    let role_label = role_opt.unwrap_or("Subagent");
    let quiet_verb = match role_opt {
        Some(role) => format!("Subagent · {role}"),
        None => "Subagent".to_string(),
    };
    let task_label = summary.trim();
    let dur_label = duration_ms.map(format_duration_ms);
    let raw_output = output.map(str::trim).filter(|s| !s.is_empty());
    let is_running_step = matches!(status, ToolCallStatus::Running);
    let show_live_preview =
        surface.subagent_live_preview && is_running_step && !is_expanded && raw_output.is_some();

    // Compact `Task N agents [background]` header row for multi-agent or background task dispatches
    if !is_expanded && (task_count > 1 || is_bg_task) {
        let row_group = SharedString::from(format!("agent-task-grp-{pane_key}-{item_key}"));
        let jump_worker_id = matched_worker_id.clone();
        return div()
            .id(("agent-subagent-hdr", scoped_key))
            .group(row_group.clone())
            .w_full()
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                if task_count == 1
                    && let Some(ref wid) = jump_worker_id
                {
                    this.toggle_inspect_worker(wid.clone(), cx);
                } else {
                    this.toggle_transcript_item(item_id);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        bicons::icon(glyph::Workflow)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .flex_none()
                            .child("Task"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(bt.text_muted)
                            .flex_none()
                            .child(format!(
                                "{task_count} agent{}",
                                if task_count == 1 { "" } else { "s" }
                            )),
                    )
                    .when(is_bg_task, |el| {
                        el.child(
                            div()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(palette.card_bg)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .flex_none()
                                .child("background"),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(dur_label, |el, dur| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(dur),
                        )
                    })
                    .child(
                        div()
                            .opacity(0.0)
                            .group_hover(row_group, |s| s.opacity(1.0))
                            .child(
                                bicons::icon(glyph::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(bt.text_faint),
                            ),
                    ),
            )
            .into_any_element();
    }

    // Collapsed finished Subagent renders as a quiet, borderless single-line header row
    if !is_expanded && !is_running_step {
        let row_group = SharedString::from(format!("agent-subagent-grp-{pane_key}-{item_key}"));
        let leading_icon: AnyElement = if matches!(status, ToolCallStatus::Failed) {
            bicons::icon(glyph::X)
                .size(px(12.0))
                .text_color(bt.danger)
                .into_any_element()
        } else {
            bicons::icon(glyph::Bot)
                .size(px(12.5))
                .text_color(step_tone)
                .into_any_element()
        };

        let inspect_id = matched_worker_id.clone();
        return div()
            .id(("agent-subagent-hdr", scoped_key))
            .group(row_group.clone())
            .w_full()
            .px(px(6.0))
            .py(px(3.5))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(ref wid) = inspect_id {
                    this.toggle_inspect_worker(wid.clone(), cx);
                } else {
                    this.toggle_transcript_item(item_id);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .size(px(14.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(leading_icon),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if matches!(status, ToolCallStatus::Failed) {
                                bt.danger
                            } else {
                                bt.text
                            })
                            .flex_none()
                            .child(quiet_verb),
                    )
                    .when(!task_label.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(bt.text_muted)
                                .truncate()
                                .min_w_0()
                                .flex_1()
                                .child(truncate_preview_chars(task_label, 100)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(dur_label, |el, dur| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(dur),
                        )
                    })
                    .child(
                        div()
                            .opacity(0.0)
                            .group_hover(row_group, |s| s.opacity(1.0))
                            .child(
                                bicons::icon(glyph::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(bt.text_faint),
                            ),
                    ),
            )
            .into_any_element();
    }

    let preview_snippet = raw_output.map(|out| {
        let lines: Vec<&str> = out.lines().collect();
        if lines.len() > 3 {
            lines[lines.len().saturating_sub(3)..].join("\n")
        } else {
            out.to_string()
        }
    });

    let status_el: AnyElement = match status {
        ToolCallStatus::Running => render_activity_indicator(
            format!("subagent-spin-{pane_key}-{item_key}"),
            surface.motion,
            &painter,
            bt,
            cx,
        ),
        ToolCallStatus::Succeeded => bicons::icon(glyph::Bot)
            .size(px(12.5))
            .text_color(step_tone)
            .into_any_element(),
        ToolCallStatus::Failed => bicons::icon(glyph::X)
            .size(px(12.0))
            .text_color(bt.danger)
            .into_any_element(),
    };

    div()
        .w_full()
        .rounded(px(10.0))
        .bg(palette.card_bg)
        .border_1()
        .border_color(if matches!(status, ToolCallStatus::Failed) {
            bt.danger.opacity(0.45)
        } else {
            palette.border_subtle
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .id(("agent-subagent-hdr", scoped_key))
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_transcript_item(item_id);
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .flex_1()
                        .child(status_el)
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(step_tone.opacity(0.14))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    bicons::icon(glyph::Bot)
                                        .size(px(11.0))
                                        .text_color(step_tone),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(step_tone)
                                        .child(role_label.to_string()),
                                ),
                        )
                        .when(!task_label.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(bt.text_muted)
                                    .truncate()
                                    .min_w_0()
                                    .flex_1()
                                    .child(truncate_preview_chars(task_label, 100)),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(dur_label, |el, dur| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(dur),
                            )
                        })
                        .child(
                            bicons::icon(if is_expanded {
                                glyph::ChevronDown
                            } else {
                                glyph::ChevronRight
                            })
                            .size(px(11.0))
                            .text_color(bt.text_faint),
                        ),
                ),
        )
        .when(show_live_preview, |el| {
            el.when_some(preview_snippet, |card, snippet| {
                card.child(
                    div()
                        .w_full()
                        .px(px(11.0))
                        .py(px(6.0))
                        .max_h(px(72.0))
                        .overflow_hidden()
                        .border_t_1()
                        .border_color(palette.border_subtle)
                        .bg(palette.terminal_well_bg)
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5 * surface.code_font_scale))
                        .line_height(px(15.0 * surface.code_font_scale))
                        .text_color(bt.text_faint)
                        .child(snippet),
                )
            })
        })
        .when(is_expanded, |el| {
            let body_text = raw_output
                .and_then(|o| truncate_tool_output(Some(o), 4000))
                .unwrap_or_else(|| truncate_preview_chars(input, 800));
            el.child(
                div()
                    .id(("agent-subagent-body", scoped_key))
                    .w_full()
                    .px(px(11.0))
                    .py(px(8.0))
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(palette.border_subtle)
                    .bg(palette.terminal_well_bg)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0 * surface.code_font_scale))
                    .line_height(px(16.0 * surface.code_font_scale))
                    .text_color(bt.text_muted)
                    .child(body_text),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_mcp_tool_card(
    item_id: Uuid,
    name: &str,
    summary: &str,
    input: &str,
    output: Option<&str>,
    status: ToolCallStatus,
    is_expanded: bool,
    duration_ms: Option<u64>,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let item_key = item_id.as_u64_pair().0;
    let scoped_key = pane_key.wrapping_mul(31) ^ item_key;
    let hover_bg = bt.element_hover;
    let step_tone = transcript_secondary(bt);
    let (server_opt, tool_name) = parse_mcp_tool_parts(name);
    let show_mcp_summary = !summary.trim().is_empty()
        && !summary.trim().eq_ignore_ascii_case(name.trim())
        && !summary.trim().eq_ignore_ascii_case(&tool_name);
    let dur_label = duration_ms.map(format_duration_ms);
    let has_details = output.is_some_and(|s| !s.trim().is_empty()) || !input.trim().is_empty();
    let is_running_step = matches!(status, ToolCallStatus::Running);

    // Collapsed finished MCP call renders as a quiet, borderless single-line header row
    if !is_expanded && !is_running_step {
        let row_group = SharedString::from(format!("agent-mcp-grp-{pane_key}-{item_key}"));
        let verb = match server_opt.as_deref() {
            Some(srv) => format!("MCP · {srv}"),
            None => "MCP".to_string(),
        };
        let leading_icon: AnyElement = if matches!(status, ToolCallStatus::Failed) {
            bicons::icon(glyph::X)
                .size(px(12.0))
                .text_color(bt.danger)
                .into_any_element()
        } else {
            bicons::icon(glyph::Plug)
                .size(px(12.5))
                .text_color(step_tone)
                .into_any_element()
        };

        return div()
            .id(("agent-mcp-hdr", scoped_key))
            .group(row_group.clone())
            .w_full()
            .px(px(6.0))
            .py(px(3.5))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .when(has_details, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_transcript_item(item_id);
                        cx.notify();
                        cx.stop_propagation();
                    }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .size(px(14.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(leading_icon),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if matches!(status, ToolCallStatus::Failed) {
                                bt.danger
                            } else {
                                bt.text
                            })
                            .flex_none()
                            .child(verb),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .flex_none()
                            .child(tool_name),
                    )
                    .when(show_mcp_summary, |el| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .truncate()
                                .min_w_0()
                                .flex_1()
                                .child(truncate_preview_chars(summary, 90)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(dur_label, |el, dur| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(dur),
                        )
                    })
                    .when(has_details, |el| {
                        el.child(
                            div()
                                .opacity(0.0)
                                .group_hover(row_group, |s| s.opacity(1.0))
                                .child(
                                    bicons::icon(glyph::ChevronRight)
                                        .size(px(11.0))
                                        .text_color(bt.text_faint),
                                ),
                        )
                    }),
            )
            .into_any_element();
    }

    let status_el: AnyElement = match status {
        ToolCallStatus::Running => transcript_running_dot(
            format!("mcp-spin-{pane_key}-{item_key}"),
            surface.motion,
            bt,
        ),
        ToolCallStatus::Succeeded => bicons::icon(glyph::Plug)
            .size(px(12.5))
            .text_color(step_tone)
            .into_any_element(),
        ToolCallStatus::Failed => bicons::icon(glyph::X)
            .size(px(12.0))
            .text_color(bt.danger)
            .into_any_element(),
    };

    div()
        .w_full()
        .rounded(px(6.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .id(("agent-mcp-hdr", scoped_key))
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .when(has_details, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_transcript_item(item_id);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.5))
                        .min_w_0()
                        .flex_1()
                        .child(status_el)
                        .child(
                            div()
                                .px(px(5.5))
                                .py(px(1.5))
                                .rounded(px(4.5))
                                .bg(step_tone.opacity(0.14))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    bicons::icon(glyph::Plug)
                                        .size(px(10.5))
                                        .text_color(step_tone),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(step_tone)
                                        .child(server_opt.unwrap_or_else(|| "mcp".to_string())),
                                ),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .flex_none()
                                .child(tool_name),
                        )
                        .when(show_mcp_summary, |el| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .truncate()
                                    .min_w_0()
                                    .flex_1()
                                    .child(truncate_preview_chars(summary, 90)),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(dur_label, |el, dur| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(dur),
                            )
                        })
                        .when(has_details, |el| {
                            el.child(
                                bicons::icon(if is_expanded {
                                    glyph::ChevronDown
                                } else {
                                    glyph::ChevronRight
                                })
                                .size(px(11.0))
                                .text_color(bt.text_faint),
                            )
                        }),
                ),
        )
        .when(is_expanded && has_details, |el| {
            let detail = truncate_tool_output(output, 4000)
                .unwrap_or_else(|| truncate_preview_chars(input, 800));
            el.child(
                div()
                    .id(("agent-mcp-body", scoped_key))
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(palette.border_subtle)
                    .bg(palette.terminal_well_bg)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(11.0 * surface.code_font_scale))
                    .line_height(px(15.5 * surface.code_font_scale))
                    .text_color(bt.text_muted)
                    .child(detail),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_inline_diff_preview(
    diff: &ToolInlineDiff,
    item_key: u64,
    max_lines: usize,
    is_collapsed_preview: bool,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    bt: &BezelTheme,
) -> AnyElement {
    let parsed_lines = parse_inline_unified_diff_lines(&diff.unified_diff);
    let code_scale = surface.code_font_scale.clamp(0.85, 1.25);
    let show_lns = surface.diff_line_numbers;

    // Color-blind mode: crisp sky blue for additions instead of green
    let add_fg: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else {
        bt.diff_add
    };
    let add_bg = add_fg.opacity(0.11);
    let add_word_bg = add_fg.opacity(0.28);
    let del_fg = bt.diff_del;
    let del_bg = del_fg.opacity(0.11);
    let del_word_bg = del_fg.opacity(0.28);

    let max_h_px = if is_collapsed_preview { 188.0 } else { 360.0 };

    // Side-by-side Split diff using `pair_split_diff_rows`
    if surface.diff_style == AgentDiffStyle::Split {
        let split_rows = pair_split_diff_rows(&parsed_lines);
        let total_rows = split_rows.len();
        let hidden_count = total_rows.saturating_sub(max_lines);
        let row_elements: Vec<AnyElement> = split_rows
            .into_iter()
            .take(max_lines)
            .enumerate()
            .map(|(row_idx, row)| {
                if row.is_full_width() {
                    let txt = row
                        .left
                        .as_ref()
                        .map(|c| c.text.clone())
                        .unwrap_or_default();
                    return div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(2.0))
                        .bg(bt.diff_hunk_bg)
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5 * code_scale))
                        .text_color(bt.text_muted)
                        .whitespace_nowrap()
                        .child(txt)
                        .into_any_element();
                }

                let render_cell = |cell_opt: Option<term_core::SplitDiffCell>, is_right: bool| {
                    let Some(cell) = cell_opt else {
                        return div()
                            .flex_1()
                            .min_w_0()
                            .bg(palette.terminal_well_bg.opacity(0.6))
                            .when(!is_right, |el| {
                                el.border_r_1().border_color(palette.border_subtle)
                            })
                            .px(px(6.0))
                            .py(px(1.0))
                            .into_any_element();
                    };
                    let (bg, fg, word_bg, prefix) = match cell.kind {
                        DiffLineKind::Added => (Some(add_bg), add_fg, add_word_bg, "+"),
                        DiffLineKind::Removed => (Some(del_bg), del_fg, del_word_bg, "-"),
                        _ => (None, bt.text_muted, gpui::transparent_black(), " "),
                    };
                    let ln_label = cell
                        .line_number
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let cell_scroll_id = item_key.wrapping_mul(1009).wrapping_add(row_idx as u64);
                    div()
                        .flex_1()
                        .min_w_0()
                        .when_some(bg, |el, col| el.bg(col))
                        .when(!is_right, |el| {
                            el.border_r_1().border_color(palette.border_subtle)
                        })
                        .px(px(6.0))
                        .py(px(1.0))
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .when(show_lns, |el| {
                            el.child(
                                div()
                                    .w(px(32.0 * code_scale))
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0 * code_scale))
                                    .text_color(bt.text_faint)
                                    .child(ln_label),
                            )
                        })
                        .child(
                            div()
                                .id((
                                    if is_right {
                                        "agent-split-r"
                                    } else {
                                        "agent-split-l"
                                    },
                                    cell_scroll_id,
                                ))
                                .flex_1()
                                .min_w_0()
                                .overflow_x_scroll()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0 * code_scale))
                                .line_height(px(16.0 * code_scale))
                                .whitespace_nowrap()
                                .child(render_word_diff_styled_text(
                                    prefix,
                                    &cell.segments,
                                    &cell.text,
                                    fg,
                                    word_bg,
                                    bt,
                                )),
                        )
                        .into_any_element()
                };

                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(render_cell(row.left, false))
                    .child(render_cell(row.right, true))
                    .into_any_element()
            })
            .collect();

        return div()
            .id(("agent-inline-diff-split", item_key))
            .w_full()
            .max_h(px(max_h_px))
            .overflow_y_scroll()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.border_subtle)
            .bg(palette.terminal_well_bg)
            .py(px(3.0))
            .flex()
            .flex_col()
            .children(row_elements)
            .when(hidden_count > 0, |el| {
                el.child(
                    div()
                        .px(px(10.0))
                        .py(px(3.0))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child(format!("… +{hidden_count} more rows")),
                )
            })
            .into_any_element();
    }

    // Precompute word-level intra-line diff segments for adjacent Removed/Added blocks
    let is_compact = surface.diff_style == AgentDiffStyle::Compact;
    let mut word_segments: Vec<Vec<WordDiffSegment>> = vec![Vec::new(); parsed_lines.len()];
    let mut idx = 0usize;
    while idx < parsed_lines.len() {
        if parsed_lines[idx].kind == DiffLineKind::Removed {
            let rem_start = idx;
            while idx < parsed_lines.len() && parsed_lines[idx].kind == DiffLineKind::Removed {
                idx += 1;
            }
            let rem_end = idx;
            let add_start = idx;
            while idx < parsed_lines.len() && parsed_lines[idx].kind == DiffLineKind::Added {
                idx += 1;
            }
            let add_end = idx;
            let pair_count = (rem_end - rem_start).min(add_end - add_start);
            for offset in 0..pair_count {
                let (old_segs, new_segs) = compute_word_diff(
                    &parsed_lines[rem_start + offset].text,
                    &parsed_lines[add_start + offset].text,
                );
                word_segments[rem_start + offset] = old_segs;
                word_segments[add_start + offset] = new_segs;
            }
        } else {
            idx += 1;
        }
    }

    let filtered: Vec<(usize, &DiffLine)> = parsed_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !is_compact || line.kind != DiffLineKind::Context)
        .collect();
    let total_lines = filtered.len();
    let effective_cap = if is_compact { max_lines.min(48) } else { max_lines };
    let hidden_count = total_lines.saturating_sub(effective_cap);
    let line_h = if is_compact { 14.5 } else { 16.5 };

    let rendered_rows: Vec<AnyElement> = filtered
        .into_iter()
        .take(effective_cap)
        .map(|(orig_idx, line)| {
            let (bg, fg, word_bg, prefix) = match line.kind {
                DiffLineKind::HunkHeader => (Some(bt.diff_hunk_bg), bt.text_muted, gpui::transparent_black(), ""),
                DiffLineKind::Added => (Some(add_bg), add_fg, add_word_bg, "+"),
                DiffLineKind::Removed => (Some(del_bg), del_fg, del_word_bg, "-"),
                DiffLineKind::Meta | DiffLineKind::Context => {
                    (None, bt.text_muted, gpui::transparent_black(), " ")
                }
            };
            let old_s = line.old_line.map(|n| n.to_string()).unwrap_or_default();
            let new_s = line.new_line.map(|n| n.to_string()).unwrap_or_default();
            let segs = &word_segments[orig_idx];

            div()
                .min_w_full()
                .px(px(8.0))
                .py(px(if is_compact { 0.5 } else { 1.0 }))
                .when_some(bg, |el, bg_col| el.bg(bg_col))
                .flex()
                .items_start()
                .gap(px(6.0))
                .when(show_lns && line.kind != DiffLineKind::HunkHeader, |el| {
                    el.child(
                        div()
                            .w(px(32.0 * code_scale))
                            .flex_none()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0 * code_scale))
                            .text_color(bt.text_faint)
                            .child(old_s),
                    )
                    .child(
                        div()
                            .w(px(32.0 * code_scale))
                            .flex_none()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0 * code_scale))
                            .text_color(bt.text_faint)
                            .child(new_s),
                    )
                })
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0 * code_scale))
                        .line_height(px(line_h * code_scale))
                        .whitespace_nowrap()
                        .child(render_word_diff_styled_text(
                            prefix,
                            segs,
                            &line.text,
                            fg,
                            word_bg,
                            bt,
                        )),
                )
                .into_any_element()
        })
        .collect();

    div()
        .id(("agent-inline-diff", item_key))
        .w_full()
        .max_h(px(max_h_px))
        .overflow_scroll()
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.border_subtle)
        .bg(palette.terminal_well_bg)
        .py(px(4.0))
        .flex()
        .flex_col()
        .children(rendered_rows)
        .when(hidden_count > 0, |el| {
            el.child(
                div()
                    .px(px(10.0))
                    .py(px(3.0))
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_faint)
                    .child(format!("… +{hidden_count} more lines")),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_tern_shell_card(
    item_id: Uuid,
    name: &str,
    summary: &str,
    input: &str,
    output: Option<&str>,
    status: ToolCallStatus,
    is_expanded: bool,
    duration_ms: Option<u64>,
    exit_code: Option<i32>,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    copied_item_key: Option<u64>,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let item_key = item_id.as_u64_pair().0;
    let is_copied = copied_item_key == Some(item_key);
    let hover_bg = bt.element_hover;
    let positive_tone: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else if is_dark {
        gpui::rgb(0x5eb878).into()
    } else {
        bt.success
    };
    let title_col: Hsla = if is_dark {
        gpui::rgb(0xd8dce4).into()
    } else {
        bt.text
    };
    let desc_col = transcript_secondary(bt);
    let shell_tone = desc_col;
    let micro_meta_col: Hsla = if is_dark {
        gpui::rgb(0x998f89).into()
    } else {
        bt.text_faint
    };
    let footer_dur_col = micro_meta_col;
    let tag_bg: Hsla = if is_dark {
        gpui::rgb(0x22242c).into()
    } else {
        palette.terminal_well_bg
    };
    let tag_fg: Hsla = if is_dark {
        gpui::rgb(0x737886).into()
    } else {
        bt.text_faint
    };
    let output_text_col: Hsla = if is_dark {
        gpui::rgb(0xd4d8e0).into()
    } else {
        bt.text
    };
    let code_scale = surface.code_font_scale.clamp(0.85, 1.25);

    let command = extract_bash_command(summary, input);
    let lang_badge = detect_shell_lang_badge(name, &command);
    let syntax_lang = match lang_badge {
        "py" => "python",
        "js" | "eval" => "javascript",
        _ => "bash",
    };
    let card_title = match lang_badge {
        "py" => "Python",
        "js" | "eval" => "Eval",
        _ => "Bash",
    };
    let intent_label = extract_shell_description(summary, input, &command);
    let footer_dur_label = duration_ms.map(format_duration_ms);

    let cmd_preview_cap = usize::from(surface.shell_cmd_preview_lines.max(1));
    let out_preview_cap = usize::from(surface.shell_output_preview_lines.max(2));

    let (cmd_preview, cmd_hidden_lines) = if is_expanded {
        (command.clone(), 0usize)
    } else {
        truncate_lines_with_remaining(&command, cmd_preview_cap)
    };

    let raw_output = output.map(str::trim_end).filter(|s| !s.is_empty());
    let (out_preview, out_hidden_lines) = match raw_output {
        Some(text) if is_expanded => (
            truncate_tool_output(Some(text), 4000).unwrap_or_default(),
            0usize,
        ),
        Some(text) => truncate_lines_with_remaining(text, out_preview_cap),
        None => (String::new(), 0usize),
    };
    let total_hidden_lines = cmd_hidden_lines.saturating_add(out_hidden_lines);
    let can_toggle = total_hidden_lines > 0
        || (is_expanded
            && (command.lines().count() > cmd_preview_cap
                || raw_output.is_some_and(|s| s.lines().count() > out_preview_cap)));

    let copy_payload = match raw_output {
        Some(out) => format!("{command}\n\n{out}"),
        None => command.clone(),
    };

    let highlighted_cmd = render_highlighted_code_block(
        &cmd_preview,
        syntax_lang,
        surface.shell_syntax_highlight,
        !surface.colorful_markdown,
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        // Clean borderless label above card: `>_ Bash  <desc>`
        .child(
            div()
                .w_full()
                .px(px(2.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .child(
                    bicons::icon(glyph::Terminal)
                        .size(px(12.5))
                        .flex_none()
                        .text_color(if matches!(status, ToolCallStatus::Failed) {
                            bt.danger
                        } else {
                            shell_tone
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(title_col)
                        .flex_none()
                        .child(card_title),
                )
                .when_some(intent_label, |el, intent| {
                    el.child(
                        div()
                            .text_size(px(12.5))
                            .text_color(desc_col)
                            .truncate()
                            .min_w_0()
                            .flex_1()
                            .child(intent),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .rounded(px(6.0))
                .bg(palette.card_bg)
                .overflow_hidden()
                .flex()
                .flex_col()
                // Command section with inline micro-metadata & bottom fade + Expand when truncated
                .child(
                    div()
                        .relative()
                        .w_full()
                        .px(px(10.0))
                        .pt(px(6.0))
                        .pb(px(if cmd_hidden_lines > 0 { 18.0 } else { 6.0 }))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(12.0 * code_scale))
                                        .line_height(px(18.5 * code_scale))
                                        .text_color(title_col)
                                        .child(highlighted_cmd),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .px(px(5.5))
                                                .py(px(1.5))
                                                .rounded(px(4.0))
                                                .bg(tag_bg)
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(tag_fg)
                                                .child(lang_badge),
                                        )
                                        .child(
                                            div()
                                                .id((
                                                    "agent-shell-copy",
                                                    pane_key.wrapping_mul(31) ^ item_key,
                                                ))
                                                .size(px(20.0))
                                                .rounded(px(4.5))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .tooltip(move |window, cx| {
                                                    Tooltip::text(
                                                        if is_copied { "Copied" } else { "Copy" },
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_transcript_text(
                                                        item_key,
                                                        copy_payload.clone(),
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }))
                                                .child(
                                                    bicons::icon(if is_copied {
                                                        glyph::Check
                                                    } else {
                                                        glyph::Copy
                                                    })
                                                    .size(px(11.0))
                                                    .text_color(if is_copied {
                                                        positive_tone
                                                    } else {
                                                        micro_meta_col
                                                    }),
                                                ),
                                        ),
                                ),
                        )
                        .when(cmd_hidden_lines > 0, |sec| {
                            sec.child(render_bottom_fade_expand(
                                SharedString::from(format!(
                                    "agent-shell-cmd-expand-{pane_key}-{item_key}"
                                )),
                                palette.card_bg,
                                is_dark,
                                bt,
                                cx.listener(move |this, _, _, cx| {
                                    this.toggle_transcript_item(item_id);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ))
                        }),
                )
                // Output well — unified charcoal tone, crisp readable text, bottom fade + Expand if truncated
                .when(!out_preview.is_empty(), |card| {
                    card.child(div().w_full().h(px(1.0)).bg(palette.border_subtle))
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .bg(palette.terminal_well_bg)
                                .child(
                                    div()
                                        .id((
                                            "agent-shell-out",
                                            pane_key.wrapping_mul(31) ^ item_key,
                                        ))
                                        .w_full()
                                        .px(px(10.0))
                                        .pt(px(6.0))
                                        .pb(px(if out_hidden_lines > 0 { 22.0 } else { 6.0 }))
                                        .when(is_expanded, |el| {
                                            el.max_h(px(300.0)).overflow_y_scroll()
                                        })
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.5 * code_scale))
                                        .line_height(px(16.5 * code_scale))
                                        .text_color(output_text_col)
                                        .child(out_preview),
                                )
                                .when(out_hidden_lines > 0, |sec| {
                                    sec.child(render_bottom_fade_expand(
                                        SharedString::from(format!(
                                            "agent-shell-out-expand-{pane_key}-{item_key}"
                                        )),
                                        palette.terminal_well_bg,
                                        is_dark,
                                        bt,
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_transcript_item(item_id);
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    ))
                                }),
                        )
                })
                // Whisper-quiet centered Collapse control only when expanded
                .when(can_toggle && is_expanded, |card| {
                    card.child(
                        div()
                            .w_full()
                            .py(px(4.0))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id((
                                        "agent-shell-toggle",
                                        pane_key.wrapping_mul(31) ^ item_key,
                                    ))
                                    .px(px(9.0))
                                    .py(px(1.5))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_transcript_item(item_id);
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(desc_col)
                                            .child("Collapse"),
                                    )
                                    .child(
                                        bicons::icon(glyph::ChevronUp)
                                            .size(px(10.5))
                                            .text_color(micro_meta_col),
                                    ),
                            ),
                    )
                })
                // Quiet bottom footer status row
                .child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(match status {
                            ToolCallStatus::Succeeded => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bicons::icon(glyph::Check)
                                        .size(px(11.5))
                                        .text_color(positive_tone),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(positive_tone)
                                        .child("Done"),
                                )
                                .when_some(footer_dur_label, |el, dur| {
                                    el.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(footer_dur_col)
                                            .child(dur),
                                    )
                                }),
                            ToolCallStatus::Running => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(transcript_running_dot(
                                    format!("shell-spin-{pane_key}-{item_key}"),
                                    surface.motion,
                                    bt,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(desc_col)
                                        .child("Running…"),
                                ),
                            ToolCallStatus::Failed => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(11.5))
                                        .text_color(bt.danger),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.danger)
                                        .child("Failed"),
                                )
                                .when_some(exit_code.filter(|&c| c != 0), |el, code| {
                                    el.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.danger)
                                            .child(format!("exit {code}")),
                                    )
                                })
                                .when_some(footer_dur_label, |el, dur| {
                                    el.child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(footer_dur_col)
                                            .child(dur),
                                    )
                                }),
                        }),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_grouped_file_reads_row(
    group_key: Uuid,
    indices: &[usize],
    snap: &AgentTranscriptState,
    total_duration_ms: u64,
    surface: &AgentSurfaceConfig,
    _palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let key_u64 = group_key.as_u64_pair().0;
    let row_group = SharedString::from(format!("agent-read-grp-{pane_key}-{key_u64}"));

    let read_entries: Vec<_> = indices
        .iter()
        .filter_map(|&item_idx| {
            let item = snap.items.get(item_idx)?;
            let TranscriptItem::ToolCall {
                id,
                summary,
                input,
                output,
                status,
                ..
            } = item
            else {
                return None;
            };
            let meta = snap
                .tool_metadata_for(*id)
                .or_else(|| item.tool_metadata())
                .unwrap_or_default();
            let raw_path = meta
                .file_path
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    let s = summary.trim();
                    (!s.is_empty()).then(|| s.to_string())
                })
                .unwrap_or_else(|| "file".to_string());
            let lines_hint = extract_read_line_range_from_input(input)
                .or_else(|| format_read_search_preview(ToolCategory::Read, output.as_deref()));
            Some((raw_path, lines_hint, *status))
        })
        .collect();

    let file_count = read_entries.len();
    let tree_rows: Vec<AnyElement> = read_entries
        .into_iter()
        .enumerate()
        .map(|(row_idx, (raw_path, lines_hint, status))| {
            let is_last = row_idx + 1 == file_count;
            let open_path = raw_path.clone();
            let has_path = raw_path != "file";

            render_file_read_tree_row(
                SharedString::from(format!("agent-read-chip-{pane_key}-{key_u64}-{row_idx}")),
                raw_path,
                lines_hint,
                status,
                is_last,
                surface,
                bt,
                cx.listener(move |this, _, _, cx| {
                    if has_path {
                        this.open_workspace_file(&open_path, cx);
                    } else {
                        this.toggle_fold_group(group_key, cx);
                    }
                    cx.stop_propagation();
                }),
            )
        })
        .collect();

    let is_dark = bt.appearance.is_dark();
    let header_icon_col = transcript_secondary(bt);
    let header_label_col = header_icon_col;
    let header_faint_col: Hsla = if is_dark {
        gpui::rgb(0x938d88).into()
    } else {
        bt.text_faint
    };

    div()
        .id(("agent-read-group", pane_key.wrapping_mul(31) ^ key_u64))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .id(("agent-read-group-hdr", pane_key.wrapping_mul(31) ^ key_u64))
                .group(row_group.clone())
                .w_full()
                .min_w_0()
                .h(px(28.0))
                .px(px(6.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .tooltip(|window, cx| Tooltip::text("Expand individual read outputs", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_fold_group(group_key, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            bicons::icon(glyph::FileText)
                                .size(px(12.5))
                                .flex_none()
                                .text_color(header_icon_col),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(header_label_col)
                                .child(format!("Read {file_count} files")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_none()
                        .when(total_duration_ms > 0, |el| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(header_faint_col)
                                    .child(format_duration_ms(total_duration_ms)),
                            )
                        })
                        .child(
                            div()
                                .opacity(0.0)
                                .group_hover(row_group, |s| s.opacity(1.0))
                                .child(
                                    bicons::icon(glyph::ChevronRight)
                                        .size(px(11.0))
                                        .text_color(header_faint_col),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .pl(px(14.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .children(tree_rows),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_expanded_read_group_with_children(
    group_key: Uuid,
    file_count: usize,
    total_duration_ms: u64,
    children: Vec<AnyElement>,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let key_u64 = group_key.as_u64_pair().0;
    let header_icon_col = transcript_secondary(bt);

    div()
        .id(("agent-read-group-exp", pane_key.wrapping_mul(31) ^ key_u64))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .id(("agent-read-group-exp-hdr", pane_key.wrapping_mul(31) ^ key_u64))
                .w_full()
                .min_w_0()
                .h(px(28.0))
                .px(px(6.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .tooltip(|window, cx| Tooltip::with_keystroke("Collapse read files", "⌃O", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_fold_group(group_key, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            bicons::icon(glyph::ChevronDown)
                                .size(px(11.0))
                                .flex_none()
                                .text_color(bt.text_faint),
                        )
                        .child(
                            bicons::icon(glyph::FileText)
                                .size(px(12.5))
                                .flex_none()
                                .text_color(header_icon_col),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(transcript_secondary(bt))
                                .child(format!("Read {file_count} files")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_none()
                        .when(total_duration_ms > 0, |el| {
                            el.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child(format_duration_ms(total_duration_ms)),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("Collapse"),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .pl(px(14.0))
                .ml(px(9.0))
                .border_l_1()
                .border_color(palette.border_subtle)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .children(children),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_folded_tool_run_row(
    group_key: Uuid,
    total_calls: usize,
    category_counts: &[(ToolCategory, usize)],
    total_duration_ms: u64,
    expanded: bool,
    surface: &AgentSurfaceConfig,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let key_u64 = group_key.as_u64_pair().0;
    let summary = format_folded_tool_summary(total_calls, category_counts);
    let secondary = transcript_secondary(bt);
    let glyphs = category_counts.iter().take(3).map(|&(category, _)| {
        bicons::icon(tool_category_glyph(category, ""))
            .size(px(12.0))
            .flex_none()
            .text_color(secondary)
    });
    let positive_tone: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else {
        bt.success
    };
    let action = if expanded { "Collapse" } else { "Expand" };
    let tip_text = format!("{action} {summary}");

    div()
        .id(("agent-fold-run", pane_key.wrapping_mul(31) ^ key_u64))
        .w_full()
        .min_w_0()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .tooltip(move |window, cx| {
            Tooltip::with_keystroke(tip_text.clone(), "⌃O", window, cx)
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_fold_group(group_key, cx);
            cx.stop_propagation();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.5))
                .min_w_0()
                .flex_1()
                .child(
                    bicons::icon(if expanded {
                        glyph::ChevronDown
                    } else {
                        glyph::ChevronRight
                    })
                    .size(px(11.0))
                    .flex_none()
                    .text_color(bt.text_faint),
                )
                .child(
                    bicons::icon(glyph::Check)
                        .size(px(11.5))
                        .flex_none()
                        .text_color(positive_tone),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(secondary)
                        .truncate()
                        .child(summary),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_none()
                .when(total_duration_ms > 0, |el| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(secondary)
                            .child(format_duration_ms(total_duration_ms)),
                    )
                })
                .children(glyphs),
        )
        .into_any_element()
}

// ── Contextual Overlays (Find, Plan, Permissions, Pi RPC, Checkpoint) ──────

#[allow(clippy::too_many_arguments)]
fn render_inline_find_bar(
    input: &Entity<TextInput>,
    query: &str,
    active_idx: usize,
    match_count: usize,
    col_max_w: Option<f32>,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let counter_label = if query.trim().is_empty() {
        String::new()
    } else if match_count == 0 {
        "0 / 0".to_string()
    } else {
        format!("{} / {}", active_idx + 1, match_count)
    };

    div()
        .w_full()
        .flex_none()
        .px(px(14.0))
        .py(px(6.0))
        .bg(palette.card_bg)
        .border_b_1()
        .border_color(palette.border_subtle)
        .flex()
        .items_center()
        .justify_center()
        .capture_key_down(cx.listener(AgentView::handle_find_capture_key_down))
        .child(
            div()
                .w_full()
                .when_some(col_max_w, |d, w| d.max_w(px(w)))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::Search)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(bt.text_faint),
                )
                .child(div().flex_1().min_w_0().child(input.clone()))
                .when(!counter_label.is_empty(), |el| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_faint)
                            .child(counter_label),
                    )
                })
                .child(
                    ghost_icon_btn(("agent-find-prev", pane_key), glyph::ChevronUp, false, bt)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_transcript_find(-1, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    ghost_icon_btn(("agent-find-next", pane_key), glyph::ChevronDown, false, bt)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_transcript_find(1, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    ghost_icon_btn(("agent-find-close", pane_key), glyph::X, false, bt)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_transcript_find(window, cx);
                            cx.stop_propagation();
                        })),
                ),
        )
        .into_any_element()
}

fn render_inline_notice(
    tone: NoticeTone,
    message: &str,
    pane_key: u64,
    is_error_banner: bool,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let accent = match tone {
        NoticeTone::Success => bt.success,
        NoticeTone::Warning => bt.warning,
        NoticeTone::Danger => bt.danger,
    };

    div()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(bt.surface)
        .border_1()
        .border_color(accent.opacity(0.35))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .flex_1()
                .child(status_dot(accent))
                .child(
                    div()
                        .id(("agent-notice-text", pane_key))
                        .min_w_0()
                        .flex_1()
                        .max_h(px(84.0))
                        .overflow_y_scroll()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(bt.text)
                        .child(message.to_string()),
                ),
        )
        .when(is_error_banner, |d| {
            let text = message.to_string();
            d.child(
                ghost_icon_btn(("copy-agent-error", pane_key), glyph::Copy, false, bt)
                    .tooltip(|window, cx| Tooltip::text("Copy full error", window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        cx.stop_propagation();
                    })),
            )
        })
        .child(
            ghost_icon_btn(("agent-notice-dismiss", pane_key), glyph::X, false, bt)
                .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if is_error_banner {
                        this.error_banner = None;
                    } else {
                        this.checkpoint_notice = None;
                    }
                    cx.notify();
                    cx.stop_propagation();
                })),
        )
        .into_any_element()
}

fn render_handoff_banner(
    from_b: AgentBackend,
    to_b: AgentBackend,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(bt.surface)
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .child(
                    bicons::icon(glyph::ArrowRightLeft)
                        .size(px(12.5))
                        .text_color(bt.accent),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(format!(
                            "Switched from {} to {}",
                            from_b.display_name(),
                            to_b.display_name()
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_none()
                .child(
                    bt.button("Carry context", ButtonStyle::Secondary, None)
                        .control_size(ControlSize::Small)
                        .id(("agent-handoff-inject", pane_key))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.inject_handoff_context(window, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    ghost_icon_btn(("agent-handoff-dismiss", pane_key), glyph::X, false, bt)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pending_handoff = None;
                            cx.notify();
                            cx.stop_propagation();
                        })),
                ),
        )
        .into_any_element()
}

fn render_checkpoint_bar(
    summary: &CheckpointDiffSummary,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(10.0))
        .bg(bt.surface)
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .flex_wrap()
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
                    bicons::icon(glyph::GitCommitHorizontal)
                        .size(px(13.0))
                        .text_color(bt.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text)
                        .child(format!("{} file(s) changed", summary.changed_files)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .child(div().text_color(bt.diff_add).child(format!("+{}", summary.additions)))
                        .child(div().text_color(bt.diff_del).child(format!("-{}", summary.deletions))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    bt.button("Diff", ButtonStyle::Secondary, None)
                        .control_size(ControlSize::Small)
                        .id(("cp-review", pane_key))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(AgentViewEvent::OpenDiff(this.cwd.clone()));
                            cx.stop_propagation();
                        })),
                )
                .child(
                    bt.button("Keep", ButtonStyle::Ghost, None)
                        .control_size(ControlSize::Small)
                        .id(("cp-keep", pane_key))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.keep_last_checkpoint(cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    bt.button("Undo", ButtonStyle::Destructive, None)
                        .control_size(ControlSize::Small)
                        .id(("cp-undo", pane_key))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.undo_last_checkpoint(cx);
                            cx.stop_propagation();
                        })),
                ),
        )
        .into_any_element()
}

/// Splits an optional `[Phase Name] Task label` prefix (emitted by `emu-todo`)
/// into `(Some("Phase Name"), "Task label")`.
fn split_plan_step_phase(label: &str) -> (Option<&str>, &str) {
    let trimmed = label.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((phase, body)) = rest.split_once(']')
    {
        let phase = phase.trim();
        let body = body.trim();
        if !phase.is_empty() && !body.is_empty() {
            return (Some(phase), body);
        }
    }
    (None, trimmed)
}

#[derive(Debug, Clone, PartialEq)]
struct PlanProgressSummary {
    total: usize,
    completed: usize,
    skipped: usize,
    has_active: bool,
    all_done: bool,
    progress_ratio: f32,
    preview_label: Option<String>,
}

fn summarize_plan_steps(steps: &[PlanStep]) -> PlanProgressSummary {
    let total = steps.len();
    let completed = steps
        .iter()
        .filter(|s| matches!(s.status, PlanStepStatus::Completed))
        .count();
    let skipped = steps
        .iter()
        .filter(|s| matches!(s.status, PlanStepStatus::Skipped))
        .count();
    let active_step = steps
        .iter()
        .find(|s| matches!(s.status, PlanStepStatus::InProgress));
    let next_pending = steps
        .iter()
        .find(|s| matches!(s.status, PlanStepStatus::Pending));
    let all_done = total > 0 && completed + skipped == total && completed > 0;
    let progress_ratio = if total > 0 {
        ((completed as f32) / (total as f32)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let preview_label = if let Some(step) = active_step {
        Some(split_plan_step_phase(&step.label).1.to_string())
    } else if all_done && skipped > 0 {
        Some(format!("{completed} completed, {skipped} skipped"))
    } else if all_done {
        Some("All tasks completed".to_string())
    } else {
        next_pending.map(|step| split_plan_step_phase(&step.label).1.to_string())
    };
    PlanProgressSummary {
        total,
        completed,
        skipped,
        has_active: active_step.is_some(),
        all_done,
        progress_ratio,
        preview_label,
    }
}

#[derive(Clone, Copy)]
struct TaskLayout {
    width: f32,
    body_height: f32,
    count_only: bool,
}

impl TaskLayout {
    fn new(width: f32, pane_height: f32, shared_row: bool) -> Self {
        Self {
            width,
            // Leave room for the header, trigger and composer in short splits.
            body_height: (pane_height - 230.0).clamp(64.0, 320.0),
            count_only: width < 220.0 || (shared_row && width < 360.0),
        }
    }
}

fn todo_popover_width(
    pane_width_px: f32,
    side_drawers_w: f32,
    dock_px: f32,
    col_max_w: f32,
) -> f32 {
    let available = pane_width_px - side_drawers_w - dock_px * 2.0;
    available.min(col_max_w).clamp(0.0, 420.0)
}

fn todo_done_color(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        gpui::rgb(0x67df9f).into()
    } else {
        bt.success
    }
}

fn todo_progress_ring(ratio: f32, green: Hsla) -> AnyElement {
    render_progress_ring(ratio, green.opacity(0.24), green)
}

#[allow(clippy::too_many_arguments)]
fn render_composer_todo_button(
    steps: &[PlanStep],
    is_open: bool,
    pop_showing: bool,
    closing_since: Option<std::time::Instant>,
    layout: TaskLayout,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let summary = summarize_plan_steps(steps);
    let done_col = todo_done_color(bt);
    let hover_bg = bt.element_hover;

    let action = if is_open { "Close tasks" } else { "View tasks" };
    let tooltip = match &summary.preview_label {
        Some(label) => format!("{action} · {label}"),
        None => action.to_string(),
    };
    let trigger = div()
        .id(("agent-composer-todo-trigger", pane_key))
        .min_w_0()
        .max_w_full()
        .when(is_open, |el| el.bg(hover_bg))
        .h(px(28.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .when(!is_open, |el| el.hover(move |s| s.bg(hover_bg)))
        .tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            if this.composer_todo_popup.take_press_was_open() {
                popover::close_popup(this, cx, |v| &mut v.composer_todo_popup);
            } else {
                this.close_all_popups(cx);
                this.composer_todo_popup.open(());
            }
            cx.notify();
        }))
        .child(todo_progress_ring(summary.progress_ratio, done_col))
        .when(!layout.count_only, |el| {
            el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(if summary.has_active { bt.text } else { bt.text_muted })
                    .child(summary.preview_label.clone().unwrap_or_else(|| "Tasks".into())),
            )
        })
        .child(
            div()
                .flex_none()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if summary.all_done {
                    done_col
                } else {
                    bt.text_muted
                })
                .child(format!("{}/{}", summary.completed, summary.total)),
        )
        .child(
            bicons::icon(if is_open {
                glyph::ChevronDown
            } else {
                glyph::ChevronUp
            })
            .size(px(12.0))
            .flex_none()
            .text_color(bt.text_faint),
        );

    let popover_el = pop_showing.then(|| {
        render_composer_todo_popover(
            steps,
            &summary,
            closing_since,
            layout,
            palette,
            pane_key,
            bt,
            cx,
        )
    });

    div()
        .relative()
        .min_w_0()
        .max_w_full()
        .flex()
        .child(popover::trigger_press(
            trigger,
            |v: &mut AgentView| &mut v.composer_todo_popup,
            cx,
        ))
        .when_some(popover_el, |el, pop| el.child(pop))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_composer_todo_popover(
    steps: &[PlanStep],
    summary: &PlanProgressSummary,
    closing_since: Option<std::time::Instant>,
    layout: TaskLayout,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let active_accent: Hsla = if is_dark {
        gpui::rgb(0x8b7cf6).into()
    } else {
        bt.accent
    };
    let active_text_col: Hsla = if is_dark {
        gpui::rgb(0xe6e9ef).into()
    } else {
        bt.text
    };
    let muted_text_col = transcript_secondary(bt);
    let faint_col = if is_dark { gpui::rgb(0x99948c).into() } else { bt.text_faint };
    let done_col = todo_done_color(bt);

    // Build rows with clean grouped phase headers whenever steps include `[Phase] ...`
    let mut body_rows: Vec<AnyElement> = Vec::with_capacity(steps.len() + 4);
    let mut last_phase: Option<&str> = None;
    for step in steps {
        let (phase, body) = split_plan_step_phase(&step.label);
        if let Some(p) = phase
            && last_phase != Some(p)
        {
            last_phase = Some(p);
            body_rows.push(
                div()
                    .w_full()
                    .pt(if body_rows.is_empty() { px(2.0) } else { px(8.0) })
                    .pb(px(2.0))
                    .px(px(6.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(faint_col)
                    .child(p.to_uppercase())
                    .into_any_element(),
            );
        }

        let is_in_progress = matches!(step.status, PlanStepStatus::InProgress);
        let is_completed = matches!(step.status, PlanStepStatus::Completed);
        let is_skipped = matches!(step.status, PlanStepStatus::Skipped);

        let icon: AnyElement = match step.status {
            PlanStepStatus::InProgress => div()
                .size(px(13.0))
                .rounded_full()
                .border_1()
                .border_color(active_accent)
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(5.0)).rounded_full().bg(active_accent))
                .into_any_element(),
            PlanStepStatus::Completed => div()
                .size(px(14.0))
                .rounded_full()
                .bg(done_col)
                .flex()
                .items_center()
                .justify_center()
                .child(bicons::icon(glyph::Check).size(px(11.0)).text_color(bt.surface))
                .into_any_element(),
            PlanStepStatus::Pending => div()
                .size(px(13.0))
                .rounded_full()
                .border_1()
                .border_color(faint_col)
                .into_any_element(),
            PlanStepStatus::Skipped => bicons::icon(glyph::Minus)
                .size(px(11.0))
                .text_color(faint_col)
                .into_any_element(),
        };

        let fg = if is_in_progress {
            active_text_col
        } else if is_completed {
            muted_text_col.opacity(0.82)
        } else if is_skipped {
            faint_col
        } else {
            muted_text_col
        };

        body_rows.push(
            div()
                .w_full()
                .flex_none()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .when(is_in_progress, |row| row.bg(active_accent.opacity(0.10)))
                .flex()
                .items_start()
                .gap(px(9.0))
                .child(
                    div()
                        .size(px(15.0))
                        .mt(px(1.5))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .when(is_in_progress, |d| d.font_weight(FontWeight::MEDIUM))
                        .when(is_completed || is_skipped, |d| d.line_through())
                        .text_color(fg)
                        .child(body.to_string()),
                )
                .into_any_element(),
        );
    }

    let card = popover::popover_card_flush(bt)
        .w(px(layout.width))
        .rounded(px(14.0))
        .when(is_dark, |el| el.bg(gpui::rgb(0x232220)))
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(12.0))
                .pt(px(10.0))
                .pb(px(9.0))
                .border_b_1()
                .border_color(palette.border_subtle.opacity(0.75))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(todo_progress_ring(summary.progress_ratio, done_col))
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
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(if summary.all_done { done_col } else { muted_text_col })
                        .child(format!("{}/{}", summary.completed, summary.total)),
                )
                .child(
                    ghost_icon_btn(("agent-plan-close", pane_key), glyph::X, false, bt)
                        .tooltip(|window, cx| Tooltip::text("Close tasks (Esc)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            popover::close_popup(this, cx, |v| &mut v.composer_todo_popup);
                            cx.stop_propagation();
                        })),
                ),
        )
        .child(
            div()
                .id(("agent-plan-body", pane_key))
                .w_full()
                .max_h(px(layout.body_height))
                .overflow_y_scroll()
                .px(px(6.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(2.5))
                .children(body_rows),
        );

    let dismissed = popover::dismiss_on_out(card, |v: &mut AgentView| &mut v.composer_todo_popup, cx);
    popover::anchored_menu_above_end(
        SharedString::from(format!("agent-todo-popover-{pane_key}")),
        dismissed.into_any_element(),
        closing_since,
    )
}

fn render_permission_gate_cards(
    prompts: &[&AgentPermissionPrompt],
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(prompts.iter().take(1).map(|prompt| {
            let idx = &prompt.id;
            let id_once = prompt.id.clone();
            let id_session = prompt.id.clone();
            let id_deny = prompt.id.clone();
            div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(11.0))
                .bg(bt.surface_raised)
                .border_1()
                .border_color(bt.warning.opacity(0.45))
                .px(px(12.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bicons::icon(glyph::ShieldAlert)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(bt.warning),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(if prompts.len() > 1 {
                                            format!("Approval required · {} pending", prompts.len())
                                        } else {
                                            "Approval required".to_string()
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(prompt.tool_name.clone()),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .id(SharedString::from(format!(
                            "approval-summary-{pane_key}-{idx}"
                        )))
                        .max_h(px(50.0))
                        .overflow_y_scroll()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(bt.text)
                        .child(prompt.summary.clone()),
                )
                .when_some(
                    prompt.detail.as_ref().filter(|d| !d.trim().is_empty()),
                    |el, detail| {
                        el.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(bt.terminal_bg)
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .text_color(bt.text_muted)
                                .id(SharedString::from(format!(
                                    "approval-detail-{pane_key}-{idx}"
                                )))
                                .max_h(px(88.0))
                                .overflow_y_scroll()
                                .child(detail.clone()),
                        )
                    },
                )
                .child({
                    let mut actions = div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0));
                    if !prompt.options.is_empty() {
                        for (opt_idx, opt) in prompt.options.iter().enumerate() {
                            let id_prompt = prompt.id.clone();
                            let opt_id = opt.option_id.clone();
                            let style = match opt.kind.as_str() {
                                "reject_once" | "reject_always" => ButtonStyle::Destructive,
                                "allow_once" => ButtonStyle::Prominent,
                                _ => ButtonStyle::Secondary,
                            };
                            actions = actions.child(
                                bt.button(opt.name.clone(), style, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "perm-opt-{pane_key}-{idx}-{opt_idx}"
                                    )))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.resolve_permission_prompt(
                                            id_prompt.clone(),
                                            &opt_id,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    })),
                            );
                        }
                    } else {
                        actions = actions
                            .child(
                                bt.button("Deny", ButtonStyle::Destructive, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!("perm-deny-{pane_key}-{idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.resolve_permission_prompt(id_deny.clone(), "deny", cx);
                                        cx.stop_propagation();
                                    })),
                            )
                            .child(
                                bt.button("Allow session", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!("perm-sess-{pane_key}-{idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.resolve_permission_prompt(
                                            id_session.clone(),
                                            "allow_session",
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    })),
                            )
                            .child(
                                bt.button("Allow once", ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!("perm-once-{pane_key}-{idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.resolve_permission_prompt(
                                            id_once.clone(),
                                            "allow_once",
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    })),
                            );
                    }
                    actions
                })
        }))
        .into_any_element()
}

fn parse_pi_ui_step_badge(raw_title: &str) -> (Option<(usize, usize)>, &str) {
    let trimmed = raw_title.trim();
    let Some(rest) = trimmed.strip_prefix('[') else {
        return (None, raw_title);
    };
    let Some((bracket, after)) = rest.split_once(']') else {
        return (None, raw_title);
    };
    let Some((cur_s, total_s)) = bracket.split_once('/') else {
        return (None, raw_title);
    };
    let Ok(cur) = cur_s.trim().parse::<usize>() else {
        return (None, raw_title);
    };
    let Ok(total) = total_s.trim().parse::<usize>() else {
        return (None, raw_title);
    };
    let clean = after.trim();
    if cur >= 1 && total >= 2 && cur <= total && !clean.is_empty() {
        (Some((cur, total)), clean)
    } else {
        (None, raw_title)
    }
}

fn is_other_option_sentinel(label: &str) -> bool {
    let trimmed = label.trim();
    trimmed == "Other\u{2026}"
        || trimmed.eq_ignore_ascii_case("other...")
        || trimmed.eq_ignore_ascii_case("other")
}

fn split_select_custom_option(options: &[String]) -> (&[String], bool) {
    if let Some(last) = options.last()
        && is_other_option_sentinel(last)
    {
        (&options[..options.len() - 1], true)
    } else {
        (options, false)
    }
}

fn pi_ui_cancel_button_label(step_badge: Option<(usize, usize)>) -> &'static str {
    if step_badge.is_some() {
        "Skip"
    } else {
        "Cancel"
    }
}

fn pi_ui_card_shell(bt: &BezelTheme) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(bt.surface_raised)
        .border_1()
        .border_color(bt.accent.opacity(0.45))
        .shadow(content_shadows())
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
}

fn pi_ui_select_header_row() -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
}

fn pi_ui_wrapping_title(bt: &BezelTheme) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .text_size(px(13.0))
        .line_height(px(19.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(bt.text)
}

fn pi_ui_wrapping_message(bt: &BezelTheme) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .text_size(px(12.0))
        .line_height(px(17.5))
        .text_color(bt.text_muted)
}

fn pi_ui_select_options_list() -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.0))
}

fn pi_ui_select_option_row(
    id: SharedString,
    is_selected: bool,
    hover_bg: Hsla,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let row_bg = if is_selected {
        bt.accent.opacity(0.12)
    } else {
        bt.surface
    };
    let row_border = if is_selected {
        bt.accent.opacity(0.55)
    } else {
        bt.border
    };
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .bg(row_bg)
        .border_1()
        .border_color(row_border)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_start()
        .gap(px(9.0))
}

fn pi_ui_input_frame(focused: bool, is_editor: bool, bt: &BezelTheme) -> gpui::Div {
    let min_h = if is_editor { px(94.0) } else { px(38.0) };
    div()
        .w_full()
        .min_w_0()
        .min_h(min_h)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(bt.input_bg)
        .border_1()
        .border_color(if focused { bt.accent } else { bt.border_strong })
        .flex()
        .flex_col()
        .justify_center()
}

#[allow(clippy::too_many_arguments)]
fn render_pi_ui_card_header(
    icon: &'static [u8],
    icon_color: Hsla,
    badge_label: &'static str,
    step_badge: Option<(usize, usize)>,
    cancel_id: String,
    cancel_elem_id: SharedString,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> gpui::Div {
    let cancel_label = pi_ui_cancel_button_label(step_badge);
    pi_ui_select_header_row()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .child(
                    bicons::icon(icon)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(icon_color),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(icon_color)
                        .child(badge_label),
                )
                .when_some(step_badge, |el, (cur, total)| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(999.0))
                            .bg(bt.surface)
                            .border_1()
                            .border_color(bt.border)
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .child(format!("{cur} of {total}")),
                    )
                }),
        )
        .child(
            div().flex_none().child(
                bt.button(cancel_label, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(cancel_elem_id)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit_pi_ui_response(cancel_id.clone(), None, Some(window), cx);
                        cx.stop_propagation();
                    })),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_pi_extension_ui_cards(
    requests: &[&PiExtensionUiRequest],
    pi_ui_input: &Entity<TextArea>,
    pi_ui_input_focused: bool,
    pi_ui_has_text: bool,
    pi_ui_select_index: usize,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let mut mounted_input = false;

    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(requests.iter().enumerate().map(|(idx, req)| {
            let req_id = req.id.clone();
            let raw_title = if req.title.trim().is_empty() {
                match req.method {
                    PiExtensionUiMethod::Select => "Select an option",
                    PiExtensionUiMethod::Confirm => "Confirm action",
                    PiExtensionUiMethod::Input => "Input requested",
                    PiExtensionUiMethod::Editor => "Edit response",
                    PiExtensionUiMethod::Notify => "Notice",
                    PiExtensionUiMethod::SetStatus => "Status",
                }
            } else {
                req.title.as_str()
            };
            let (step_badge, clean_title) = parse_pi_ui_step_badge(raw_title);
            let title_text = clean_title.to_string();
            let msg_text = req
                .message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            match req.method {
                PiExtensionUiMethod::Notify | PiExtensionUiMethod::SetStatus => {
                    let dismiss_id = req_id.clone();
                    let body = match (&msg_text, req.title.trim().is_empty()) {
                        (Some(m), false) => format!("{title_text}: {m}"),
                        (Some(m), true) => m.clone(),
                        (None, _) => title_text,
                    };
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(9.0))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    bicons::icon(glyph::Info)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(body),
                                ),
                        )
                        .child(
                            ghost_icon_btn(
                                SharedString::from(format!("pi-ui-dismiss-{pane_key}-{idx}")),
                                glyph::X,
                                false,
                                bt,
                            )
                            .flex_none()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dismiss_pi_ui_request(dismiss_id.clone(), cx);
                                cx.stop_propagation();
                            })),
                        )
                        .into_any_element()
                }

                PiExtensionUiMethod::Select => {
                    let cancel_id = req_id.clone();
                    let (selectable_slice, allows_custom) =
                        split_select_custom_option(&req.options);
                    let selectable: Vec<(String, Option<String>)> = selectable_slice
                        .iter()
                        .enumerate()
                        .map(|(i, opt)| {
                            let desc = req
                                .option_descriptions
                                .get(i)
                                .and_then(|d| d.clone());
                            (opt.clone(), desc)
                        })
                        .collect();
                    let active_idx = if selectable.is_empty() {
                        0
                    } else {
                        pi_ui_select_index.min(selectable.len() - 1)
                    };
                    let mount_custom_input = allows_custom && !mounted_input;
                    if mount_custom_input {
                        mounted_input = true;
                    }
                    let custom_submit_id = req_id.clone();
                    let custom_fallback_id = req_id.clone();
                    let hint_text = if !selectable.is_empty() && allows_custom {
                        format!(
                            "↑↓ choose · 1–{} pick · Tab custom · Esc {}",
                            selectable.len().min(9),
                            pi_ui_cancel_button_label(step_badge).to_ascii_lowercase()
                        )
                    } else if !selectable.is_empty() {
                        format!(
                            "↑↓ choose · 1–{} pick · Enter select · Esc {}",
                            selectable.len().min(9),
                            pi_ui_cancel_button_label(step_badge).to_ascii_lowercase()
                        )
                    } else {
                        format!(
                            "Enter to submit · Shift+Enter for newline · Esc {}",
                            pi_ui_cancel_button_label(step_badge).to_ascii_lowercase()
                        )
                    };

                    pi_ui_card_shell(bt)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if !this.focus_handle.is_focused(window) {
                                    window.focus(&this.focus_handle, cx);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(render_pi_ui_card_header(
                            glyph::MessageSquare,
                            bt.accent,
                            "Question",
                            step_badge,
                            cancel_id,
                            SharedString::from(format!("pi-ui-sel-cancel-{pane_key}-{idx}")),
                            bt,
                            cx,
                        ))
                        .child(pi_ui_wrapping_title(bt).child(title_text))
                        .when_some(msg_text, |el, msg| {
                            el.child(pi_ui_wrapping_message(bt).child(msg))
                        })
                        .when(!selectable.is_empty(), |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "pi-ui-sel-opts-{pane_key}-{idx}"
                                    )))
                                    .w_full()
                                    .min_w_0()
                                    .max_h(px(240.0))
                                    .overflow_y_scroll()
                                    .child(pi_ui_select_options_list().children(
                                        selectable.into_iter().enumerate().map(
                                            |(opt_idx, (opt, desc))| {
                                                let pick_id = req_id.clone();
                                                let opt_val = opt.clone();
                                                let is_selected =
                                                    !pi_ui_input_focused && opt_idx == active_idx;
                                                let badge_bg = if is_selected {
                                                    bt.accent
                                                } else {
                                                    bt.surface_raised
                                                };
                                                let badge_fg = if is_selected {
                                                    bt.bg
                                                } else {
                                                    bt.text_muted
                                                };
                                                pi_ui_select_option_row(
                                                    SharedString::from(format!(
                                                        "pi-ui-sel-{pane_key}-{idx}-{opt_idx}"
                                                    )),
                                                    is_selected,
                                                    hover_bg,
                                                    bt,
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.submit_pi_ui_response(
                                                            pick_id.clone(),
                                                            Some(opt_val.clone()),
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.stop_propagation();
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .w(px(20.0))
                                                        .h(px(20.0))
                                                        .flex_none()
                                                        .rounded(px(5.0))
                                                        .bg(badge_bg)
                                                        .border_1()
                                                        .border_color(if is_selected {
                                                            bt.accent
                                                        } else {
                                                            bt.border
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .font_family(bt.font_mono.clone())
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(badge_fg)
                                                        .child(format!("{}", opt_idx + 1)),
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
                                                                .w_full()
                                                                .min_w_0()
                                                                .text_size(px(12.5))
                                                                .line_height(px(18.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(bt.text)
                                                                .child(opt),
                                                        )
                                                        .when_some(desc, |d_el, d| {
                                                            d_el.child(
                                                                div()
                                                                    .w_full()
                                                                    .min_w_0()
                                                                    .text_size(px(11.5))
                                                                    .line_height(px(16.0))
                                                                    .text_color(bt.text_muted)
                                                                    .child(d),
                                                            )
                                                        }),
                                                )
                                            },
                                        ),
                                    )),
                            )
                        })
                        .when(mount_custom_input, |el| {
                            let send_style = if pi_ui_has_text {
                                ButtonStyle::Prominent
                            } else {
                                ButtonStyle::Secondary
                            };
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_end()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                pi_ui_input_frame(
                                                    pi_ui_input_focused,
                                                    false,
                                                    bt,
                                                )
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.pi_ui_input.update(cx, |i, cx| {
                                                            i.focus(window, cx);
                                                        });
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(pi_ui_input.clone()),
                                            ),
                                    )
                                    .child(
                                        div().flex_none().pb(px(3.0)).child(
                                            bt.button("Send", send_style, None)
                                                .control_size(ControlSize::Small)
                                                .id(SharedString::from(format!(
                                                    "pi-ui-sel-custom-{pane_key}-{idx}"
                                                )))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let val = this
                                                            .pi_ui_input
                                                            .read(cx)
                                                            .value()
                                                            .trim()
                                                            .to_string();
                                                        if val.is_empty() {
                                                            this.pi_ui_input.update(cx, |i, cx| {
                                                                i.focus(window, cx);
                                                            });
                                                        } else {
                                                            this.submit_pi_ui_response(
                                                                custom_submit_id.clone(),
                                                                Some(val),
                                                                Some(window),
                                                                cx,
                                                            );
                                                        }
                                                        cx.stop_propagation();
                                                    },
                                                )),
                                        ),
                                    ),
                            )
                        })
                        .when(allows_custom && !mount_custom_input, |el| {
                            el.child(
                                pi_ui_select_option_row(
                                    SharedString::from(format!(
                                        "pi-ui-sel-other-{pane_key}-{idx}"
                                    )),
                                    false,
                                    hover_bg,
                                    bt,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.submit_pi_ui_response(
                                        custom_fallback_id.clone(),
                                        Some("Other\u{2026}".to_string()),
                                        Some(window),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::Pencil)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(bt.text_muted)
                                        .child("Other\u{2026}"),
                                ),
                            )
                        })
                        .child(
                            div()
                                .w_full()
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(hint_text),
                        )
                        .into_any_element()
                }

                PiExtensionUiMethod::Confirm => {
                    let yes_id = req_id.clone();
                    let no_id = req_id.clone();
                    let header_cancel_id = req_id.clone();
                    pi_ui_card_shell(bt)
                        .border_color(bt.warning.opacity(0.45))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if !this.focus_handle.is_focused(window) {
                                    window.focus(&this.focus_handle, cx);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(render_pi_ui_card_header(
                            glyph::ShieldAlert,
                            bt.warning,
                            "Confirmation",
                            step_badge,
                            header_cancel_id,
                            SharedString::from(format!("pi-ui-cfm-cancel-{pane_key}-{idx}")),
                            bt,
                            cx,
                        ))
                        .child(pi_ui_wrapping_title(bt).child(title_text))
                        .when_some(msg_text, |el, msg| {
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .bg(bt.surface)
                                    .border_1()
                                    .border_color(bt.border)
                                    .child(pi_ui_wrapping_message(bt).child(msg)),
                            )
                        })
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
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .child("Enter to confirm · Esc to cancel"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            bt.button("Cancel", ButtonStyle::Secondary, None)
                                                .control_size(ControlSize::Small)
                                                .id(SharedString::from(format!(
                                                    "pi-ui-cfm-no-{pane_key}-{idx}"
                                                )))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.submit_pi_ui_response(
                                                            no_id.clone(),
                                                            Some("false".to_string()),
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.stop_propagation();
                                                    },
                                                )),
                                        )
                                        .child(
                                            bt.button("Confirm", ButtonStyle::Prominent, None)
                                                .control_size(ControlSize::Small)
                                                .id(SharedString::from(format!(
                                                    "pi-ui-cfm-yes-{pane_key}-{idx}"
                                                )))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.submit_pi_ui_response(
                                                            yes_id.clone(),
                                                            Some("true".to_string()),
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.stop_propagation();
                                                    },
                                                )),
                                        ),
                                ),
                        )
                        .into_any_element()
                }

                PiExtensionUiMethod::Input | PiExtensionUiMethod::Editor => {
                    let is_editor = req.method == PiExtensionUiMethod::Editor;
                    let submit_id = req_id.clone();
                    let cancel_id = req_id.clone();
                    let header_cancel_id = req_id.clone();
                    let cancel_label = pi_ui_cancel_button_label(step_badge);
                    let mount_here = !mounted_input;
                    if mount_here {
                        mounted_input = true;
                    }
                    let hint = if is_editor {
                        format!(
                            "⌘Enter to submit · Esc to {}",
                            cancel_label.to_ascii_lowercase()
                        )
                    } else {
                        format!(
                            "Enter to submit · Shift+Enter for newline · Esc to {}",
                            cancel_label.to_ascii_lowercase()
                        )
                    };

                    pi_ui_card_shell(bt)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.pi_ui_input.update(cx, |i, cx| i.focus(window, cx));
                                cx.stop_propagation();
                            }),
                        )
                        .child(render_pi_ui_card_header(
                            if is_editor {
                                glyph::Pencil
                            } else {
                                glyph::MessageSquare
                            },
                            bt.accent,
                            if is_editor {
                                "Edit response"
                            } else {
                                "Question"
                            },
                            step_badge,
                            header_cancel_id,
                            SharedString::from(format!("pi-ui-in-hdr-cancel-{pane_key}-{idx}")),
                            bt,
                            cx,
                        ))
                        .child(pi_ui_wrapping_title(bt).child(title_text))
                        .when_some(msg_text, |el, msg| {
                            el.child(pi_ui_wrapping_message(bt).child(msg))
                        })
                        .when(mount_here, |el| {
                            el.child(
                                pi_ui_input_frame(pi_ui_input_focused, is_editor, bt)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.pi_ui_input
                                                .update(cx, |i, cx| i.focus(window, cx));
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(pi_ui_input.clone()),
                            )
                        })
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
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .child(hint),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            bt.button(cancel_label, ButtonStyle::Secondary, None)
                                                .control_size(ControlSize::Small)
                                                .id(SharedString::from(format!(
                                                    "pi-ui-in-cancel-{pane_key}-{idx}"
                                                )))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.submit_pi_ui_response(
                                                            cancel_id.clone(),
                                                            None,
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.stop_propagation();
                                                    },
                                                )),
                                        )
                                        .child(
                                            bt.button("Submit", ButtonStyle::Prominent, None)
                                                .control_size(ControlSize::Small)
                                                .id(SharedString::from(format!(
                                                    "pi-ui-in-ok-{pane_key}-{idx}"
                                                )))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let val = this
                                                            .pi_ui_input
                                                            .read(cx)
                                                            .value()
                                                            .to_string();
                                                        this.submit_pi_ui_response(
                                                            submit_id.clone(),
                                                            Some(val),
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.stop_propagation();
                                                    },
                                                )),
                                        ),
                                ),
                        )
                        .into_any_element()
                }
            }
        }))
        .into_any_element()
}

fn render_pi_retry_pill(retry: &PiRetryStatus, bt: &BezelTheme) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .px(px(11.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(bt.surface)
        .border_1()
        .border_color(bt.warning.opacity(0.35))
        .flex()
        .items_center()
        .gap(px(7.0))
        .child(status_dot(bt.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .truncate()
                .child(format_pi_retry_label(retry)),
        )
        .into_any_element()
}

fn render_pi_compaction_pill(
    status: &PiCompactionStatus,
    sig: String,
    motion: AgentMotionMode,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let painter = Painter::of(cx);
    let pill = div()
        .min_w_0()
        .px(px(4.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .when(status.active, |el| {
                    el.child(render_activity_indicator(
                        format!("pi-compact-spin-{pane_key}"),
                        motion,
                        &painter,
                        bt,
                        cx,
                    ))
                })
                .when(!status.active, |el| {
                    el.child(
                        bicons::icon(glyph::Check)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(bt.success),
                    )
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(transcript_secondary(bt))
                        .truncate()
                        .child(if status.active {
                            "Compacting context…".to_string()
                        } else {
                            format_pi_compaction_summary(status)
                        }),
                ),
        )
        .when(!status.active, |el| {
            el.child(
                ghost_icon_btn(("pi-compact-dismiss", pane_key), glyph::X, false, bt)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dismissed_compaction_sig = Some(sig.clone());
                        cx.notify();
                        cx.stop_propagation();
                    })),
            )
        })
        .into_any_element();

    div()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(pill)
        .into_any_element()
}

fn render_pi_queue_strip(
    queued: &[PiQueuedMessage],
    steering: PiQueueMode,
    bt: &BezelTheme,
) -> AnyElement {
    let steers = queued.iter().filter(|msg| msg.kind == PiQueueKind::Steer).count();
    let follow_ups = queued.len() - steers;
    div()
        .w_full()
        .flex()
        .gap(px(12.0))
        .text_size(px(11.5))
        .text_color(bt.text_muted)
        .when(steers > 0, |row| {
            let label = if steering == PiQueueMode::All || steers == 1 {
                format!("Next step: {steers} pending")
            } else {
                format!("One per step: {steers} pending")
            };
            row.child(div().text_color(bt.accent).child(label))
        })
        .when(follow_ups > 0, |row| row.child(format!("After this run: {follow_ups} pending")))
        .when_some(queued.first(), |row, message| {
            row.child(div().min_w_0().flex_1().truncate().child(truncate_single_line_preview(&message.text, 80)))
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_recap_card(
    recap: &ThreadRecap,
    copied: bool,
    editorial_footer: bool,
    col_max_w: Option<f32>,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let recap_for_copy = recap.clone();
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;

    if editorial_footer {
        let group_name = SharedString::from(format!("agent-recap-footer-{pane_key}"));
        let summary_text = if !recap.goal.trim().is_empty() {
            let mut parts = vec![recap.goal.trim().to_string()];
            if let Some(takeaway) = recap
                .key_takeaways
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != recap.goal.trim())
            {
                parts.push(takeaway.to_string());
            }
            truncate_preview_chars(&parts.join(" "), 260)
        } else {
            format!(
                "{} turns · {} tools",
                recap.turn_count, recap.tool_calls_total
            )
        };
        let recap_icon_col: Hsla = if is_dark {
            gpui::rgb(0x747986).into()
        } else {
            bt.text_faint
        };
        let recap_text_col: Hsla = if is_dark {
            gpui::rgb(0x8d929f).into()
        } else {
            bt.text_muted
        };
        let done_col: Hsla = if is_dark {
            gpui::rgb(0x5eb878).into()
        } else {
            bt.success
        };

        return div()
            .w_full()
            .flex_none()
            .px(px(24.0))
            .pt(px(4.0))
            .pb(px(6.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .when_some(col_max_w, |d, w| d.max_w(px(w)))
                    .group(group_name.clone())
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(7.0))
                            .min_w_0()
                            .flex_1()
                            .child(
                                bicons::icon(glyph::RotateCcw)
                                    .size(px(12.0))
                                    .mt(px(3.5))
                                    .flex_none()
                                    .text_color(recap_icon_col),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .italic()
                                    .text_size(px(12.5))
                                    .line_height(px(19.0))
                                    .text_color(recap_text_col)
                                    .child(summary_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_none()
                            .opacity(if copied { 1.0 } else { 0.0 })
                            .group_hover(group_name, |s| s.opacity(1.0))
                            .child(
                                div()
                                    .id(("agent-recap-copy", pane_key))
                                    .size(px(20.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            if copied { "Copied recap" } else { "Copy recap" },
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_recap(&recap_for_copy, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(if copied {
                                            glyph::Check
                                        } else {
                                            glyph::Copy
                                        })
                                        .size(px(11.0))
                                        .text_color(if copied {
                                            done_col
                                        } else {
                                            recap_icon_col
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("agent-recap-close", pane_key))
                                    .size(px(20.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| Tooltip::text("Dismiss recap", window, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.recap_open = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(11.0))
                                            .text_color(recap_icon_col),
                                    ),
                            ),
                    ),
            )
            .into_any_element();
    }

    div()
        .w_full()
        .flex_none()
        .px(px(24.0))
        .pt(px(10.0))
        .flex()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(col_max_w.unwrap_or(COLUMN_MAX_W)))
                .rounded(px(10.0))
                .bg(palette.card_bg)
                .border_1()
                .border_color(palette.border_subtle)
                .px(px(14.0))
                .py(px(10.0))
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
                                    bicons::icon(glyph::RotateCcw)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Thread Recap"),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .child(format!(
                                            "{} turns · {} tools",
                                            recap.turn_count, recap.tool_calls_total
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    bt.button(
                                        if copied { "Copied" } else { "Copy" },
                                        ButtonStyle::Ghost,
                                        None,
                                    )
                                    .control_size(ControlSize::Small)
                                    .id(("agent-recap-copy", pane_key))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_recap(&recap_for_copy, cx);
                                        cx.stop_propagation();
                                    })),
                                )
                                .child(
                                    ghost_icon_btn(
                                        ("agent-recap-close", pane_key),
                                        glyph::X,
                                        false,
                                        bt,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.recap_open = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    })),
                                ),
                        ),
                )
                .when(!recap.goal.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(bt.text)
                            .child(truncate_preview_chars(&recap.goal, 180)),
                    )
                })
                .when(!recap.files_touched.is_empty(), |el| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(recap.files_touched.join(", ")),
                    )
                }),
        )
        .into_any_element()
}

fn render_history_row(
    entry: &SessionHistoryEntry,
    is_active: bool,
    selected: bool,
    live: bool,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let target = (entry.id.clone(), entry.cwd.clone(), entry.backend);
    let pin_id = entry.id.clone();
    let del_id = entry.id.clone();
    let group_name = SharedString::from(format!("hist-row-{pane_key}-{}", entry.id));

    div()
        .id(SharedString::from(format!("hist-item-{pane_key}-{}", entry.id)))
        .group(group_name.clone())
        .w_full()
        .h(px(50.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .when(selected, |el| el.bg(bt.element_active))
        .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.close_history(window, cx);
            if !is_active {
                this.open_chat(Some(target.clone()), cx);
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(if is_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(bt.text)
                        .truncate()
                        .child(entry.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(if live { bt.accent } else { bt.text_muted })
                        .truncate()
                        .child(history_picker::subtitle(entry, live, is_active)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_none()
                .when(live, |row| row.hidden())
                .opacity(if entry.pinned { 1.0 } else { 0.0 })
                .group_hover(group_name, |s| s.opacity(1.0))
                .child(
                    div()
                        .id(SharedString::from(format!("hist-pin-{pane_key}-{}", entry.id)))
                        .size(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_pin_history_entry(pin_id.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(bicons::icon(glyph::Pin).size(px(10.5)).text_color(
                            if entry.pinned {
                                bt.accent
                            } else {
                                bt.text_faint
                            },
                        )),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("hist-del-{pane_key}-{}", entry.id)))
                        .size(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.delete_history_entry(del_id.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(glyph::Trash)
                                .size(px(10.5))
                                .text_color(bt.text_faint),
                        ),
                ),
        )
        .into_any_element()
}

// ── Options / Pi Config Slide-Over Drawer ──────────────────────────────────

fn render_config_drawer(
    view: &AgentView,
    cfg: &AgentHarnessSettings,
    pane_key: u64,
    overlay: bool,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let pi = &cfg.pi;

    let thinking_idx = ThinkingVisibility::ALL
        .iter()
        .position(|&v| v == cfg.thinking_visibility)
        .unwrap_or(0);
    let protocol_idx = AgentProtocolMode::ALL
        .iter()
        .position(|&m| m == cfg.protocol_mode)
        .unwrap_or(0);
    let steer_idx = PiQueueMode::ALL
        .iter()
        .position(|&m| m == pi.steering_mode)
        .unwrap_or(0);
    let follow_idx = PiQueueMode::ALL
        .iter()
        .position(|&m| m == pi.follow_up_mode)
        .unwrap_or(0);
    let dbl_esc_idx = PiDoubleEscapeAction::ALL
        .iter()
        .position(|&a| a == pi.double_escape_action)
        .unwrap_or(0);

    // Quick thread actions kept cleanly out of the main top bar
    let quick_actions = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            bt.button("Export", ButtonStyle::Secondary, None)
                .control_size(ControlSize::Small)
                .id(("opt-export", pane_key))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.export_transcript(cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            bt.button("Recap", ButtonStyle::Secondary, None)
                .control_size(ControlSize::Small)
                .id(("opt-recap", pane_key))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_recap(cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            bt.button("Git Diff", ButtonStyle::Secondary, None)
                .control_size(ControlSize::Small)
                .id(("opt-diff", pane_key))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.emit(AgentViewEvent::OpenDiff(this.cwd.clone()));
                    cx.stop_propagation();
                })),
        )
        .child(
            bt.button("Terminal", ButtonStyle::Secondary, None)
                .control_size(ControlSize::Small)
                .id(("opt-term", pane_key))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.emit(AgentViewEvent::SwitchToTerminal(this.pane_id));
                    cx.stop_propagation();
                })),
        );

    let pi_thinking_pills = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(4.0))
        .children(PiThinkingLevel::ALL.iter().copied().map(|level| {
            let selected = pi.default_thinking_level == level;
            let tone = pi_thinking_level_color(level, bt);
            div()
                .id(SharedString::from(format!(
                    "pi-opt-think-{pane_key}-{}",
                    level.cli_value()
                )))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(if selected {
                    bt.element_active
                } else {
                    bt.surface_raised
                })
                .border_1()
                .border_color(if selected {
                    tone.opacity(0.55)
                } else {
                    bt.border_faint
                })
                .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .text_size(px(10.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected { tone } else { bt.text_muted })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_pi_settings(|pi| pi.default_thinking_level = level, cx);
                    cx.stop_propagation();
                }))
                .child(pi_thinking_short_label(level))
        }));

    let pi_section = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(bt.field_label("Emu Runtime"))
        .child(
            bt.group_box()
                .child(
                    bt.card_row(true)
                        .flex_col()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Default thinking level"),
                        )
                        .child(pi_thinking_pills),
                )
                .child(render_config_toggle_row(
                    "pi-hide-thinking",
                    pane_key,
                    false,
                    "Hide thinking blocks",
                    "Omit reasoning blocks from the transcript",
                    pi.hide_thinking_block,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.mutate_pi_settings(
                            |pi| pi.hide_thinking_block = !pi.hide_thinking_block,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ))
                .child(
                    bt.card_row(false)
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Steering queue"),
                        )
                        .child(bt.segmented(
                            SharedString::from(format!("pi-opt-steer-{pane_key}")),
                            PiQueueMode::ALL.iter().map(|m| m.label()),
                            steer_idx,
                            cx.listener(|this, idx: &usize, _, cx| {
                                if let Some(&mode) = PiQueueMode::ALL.get(*idx) {
                                    this.mutate_pi_settings(|pi| pi.steering_mode = mode, cx);
                                }
                            }),
                        )),
                )
                .child(
                    bt.card_row(false)
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Follow-up queue"),
                        )
                        .child(bt.segmented(
                            SharedString::from(format!("pi-opt-follow-{pane_key}")),
                            PiQueueMode::ALL.iter().map(|m| m.label()),
                            follow_idx,
                            cx.listener(|this, idx: &usize, _, cx| {
                                if let Some(&mode) = PiQueueMode::ALL.get(*idx) {
                                    this.mutate_pi_settings(|pi| pi.follow_up_mode = mode, cx);
                                }
                            }),
                        )),
                )
                .child(render_config_toggle_row(
                    "pi-auto-compact",
                    pane_key,
                    false,
                    "Auto-compaction",
                    "Compact context near token limit",
                    pi.compaction.enabled,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.mutate_pi_settings(
                            |pi| pi.compaction.enabled = !pi.compaction.enabled,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ))
                .child(render_config_toggle_row(
                    "pi-auto-retry",
                    pane_key,
                    false,
                    "Auto-retry",
                    "Retry transient provider failures",
                    pi.retry.enabled,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.mutate_pi_settings(|pi| pi.retry.enabled = !pi.retry.enabled, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(
                    bt.card_row(false)
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Double-Esc action"),
                        )
                        .child(bt.segmented(
                            SharedString::from(format!("pi-opt-dbl-esc-{pane_key}")),
                            PiDoubleEscapeAction::ALL.iter().map(|a| a.label()),
                            dbl_esc_idx,
                            cx.listener(|this, idx: &usize, _, cx| {
                                if let Some(&action) = PiDoubleEscapeAction::ALL.get(*idx) {
                                    this.mutate_pi_settings(
                                        |pi| pi.double_escape_action = action,
                                        cx,
                                    );
                                }
                            }),
                        )),
                )
                .child(render_config_toggle_row(
                    "pi-sync-json",
                    pane_key,
                    false,
                    "Sync ~/.pi/agent/settings.json",
                    "Keep Emu CLI global config synced",
                    pi.sync_to_pi_json,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.mutate_pi_settings(
                            |pi| pi.sync_to_pi_json = !pi.sync_to_pi_json,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )),
        );

    let transcript_section = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(bt.field_label("Transcript"))
        .child(
            bt.group_box()
                .child(render_config_toggle_row(
                    "auto-fold",
                    pane_key,
                    true,
                    "Fold completed tool runs",
                    "Group consecutive tool calls (⌃O)",
                    cfg.auto_fold_tools,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.update_agent_config(|c| c.auto_fold_tools = !c.auto_fold_tools, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(render_config_toggle_row(
                    "inline-diffs",
                    pane_key,
                    false,
                    "Inline edit diffs",
                    "Preview +/- hunks on file edits",
                    cfg.inline_tool_diffs,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.update_agent_config(
                            |c| c.inline_tool_diffs = !c.inline_tool_diffs,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ))
                .child(render_config_toggle_row(
                    "plan-widget",
                    pane_key,
                    false,
                    "Live tasks panel",
                    "Show tasks checklist to the right of chat",
                    cfg.show_plan_widget,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.update_agent_config(|c| c.show_plan_widget = !c.show_plan_widget, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(render_config_toggle_row(
                    "token-cost",
                    pane_key,
                    false,
                    "Token cost readout",
                    "Show cost in footer and tooltip",
                    cfg.show_token_cost,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.update_agent_config(|c| c.show_token_cost = !c.show_token_cost, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(render_config_toggle_row(
                    "compact-density",
                    pane_key,
                    false,
                    "Compact spacing",
                    "Tighter rhythm between turns",
                    cfg.compact_transcript,
                    bt,
                    cx.listener(|this, _, _, cx| {
                        this.update_agent_config(
                            |c| c.compact_transcript = !c.compact_transcript,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ))
                .child(
                    bt.card_row(false)
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Thinking blocks"),
                        )
                        .child(bt.segmented(
                            SharedString::from(format!("agent-opt-thinking-{pane_key}")),
                            ThinkingVisibility::ALL.iter().map(|v| v.label()),
                            thinking_idx,
                            cx.listener(|this, idx: &usize, _, cx| {
                                if let Some(&vis) = ThinkingVisibility::ALL.get(*idx) {
                                    this.update_agent_config(|c| c.thinking_visibility = vis, cx);
                                }
                            }),
                        )),
                )
                .child(
                    bt.card_row(false)
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Protocol mode"),
                        )
                        .child(bt.segmented(
                            SharedString::from(format!("agent-opt-proto-{pane_key}")),
                            ["Auto", "ACP", "JSON Stream"],
                            protocol_idx,
                            cx.listener(|this, idx: &usize, _, cx| {
                                if let Some(&mode) = AgentProtocolMode::ALL.get(*idx) {
                                    this.update_agent_config(|c| c.protocol_mode = mode, cx);
                                }
                            }),
                        )),
                ),
        );

    let priority_configs = select_context_hud_configs(&view.config_discovery.entries);
    let res = &view.pi_resources;
    let resources_section = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(bt.field_label("Context & Resources"))
                .when(view.config_loading || view.pi_resources_loading, |el| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child("Scanning…"),
                    )
                }),
        )
        .when(!priority_configs.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(priority_configs.into_iter().enumerate().map(|(idx, (label, path))| {
                        div()
                            .id(SharedString::from(format!("opt-cfg-chip-{pane_key}-{idx}")))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_faint)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.emit(AgentViewEvent::OpenFile(path.clone()));
                                cx.stop_propagation();
                            }))
                            .child(label)
                    })),
            )
        })
        .when_some(
            res.global_settings_path
                .as_ref()
                .filter(|_| res.global_settings_exists),
            |el, path| {
                let p = path.clone();
                el.child(render_resource_file_row(
                    "opt-pi-global",
                    "~/.pi/agent/settings.json",
                    p,
                    pane_key,
                    bt,
                    cx,
                ))
            },
        )
        .when(
            res.project_settings_exists && !res.project_settings_path.as_os_str().is_empty(),
            |el| {
                el.child(render_resource_file_row(
                    "opt-pi-proj",
                    ".pi/settings.json",
                    res.project_settings_path.clone(),
                    pane_key,
                    bt,
                    cx,
                ))
            },
        )
        .when(
            !res.extensions.is_empty() || !res.skills.is_empty() || !res.prompts.is_empty(),
            |el| {
                el.child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child(format!(
                            "{} extensions · {} skills · {} prompts",
                            res.extensions.len(),
                            res.skills.len(),
                            res.prompts.len()
                        )),
                )
            },
        );

    div()
        .when(overlay, |el| el.w_full())
        .when(!overlay, |el| el.w(px(CONFIG_WIDTH)).flex_none())
        .h_full()
        .bg(bt.surface)
        .border_l_1()
        .border_color(bt.border_faint)
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(TOP_BAR_H))
                .px(px(12.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .flex_none()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child("Options"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            ghost_icon_btn(
                                ("agent-opt-refresh", pane_key),
                                glyph::RefreshCw,
                                false,
                                bt,
                            )
                            .tooltip(|window, cx| Tooltip::text("Rescan resources", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_config_discovery(cx);
                                cx.stop_propagation();
                            })),
                        )
                        .child(
                            ghost_icon_btn(("agent-opt-close", pane_key), glyph::X, false, bt)
                                .tooltip(|window, cx| Tooltip::text("Close", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.config_drawer_open = false;
                                    cx.notify();
                                    cx.stop_propagation();
                                })),
                        ),
                ),
        )
        .child(
            scroll::Viewport::new(
                format!("agent-config-vp-{pane_key}"),
                div()
                    .id(("agent-config-scroll", pane_key))
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(quick_actions)
                    .child(pi_section)
                    .child(transcript_section)
                    .child(resources_section),
                Axis::Vertical,
            )
            .fill()
            .track_scroll(&view.config_drawer_scroll),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_config_toggle_row(
    id_suffix: &'static str,
    pane_key: u64,
    first: bool,
    title: &'static str,
    subtitle: &'static str,
    checked: bool,
    bt: &BezelTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    bt.card_row(first)
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.5))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .truncate()
                        .child(subtitle),
                ),
        )
        .child(
            bt.toggle(checked)
                .id(SharedString::from(format!(
                    "agent-opt-tog-{pane_key}-{id_suffix}"
                )))
                .on_click(on_click),
        )
        .into_any_element()
}

fn render_resource_file_row(
    id_prefix: &'static str,
    label: &'static str,
    path: PathBuf,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    div()
        .id(SharedString::from(format!("{id_prefix}-{pane_key}")))
        .w_full()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .on_click(cx.listener(move |_this, _, _, cx| {
            cx.emit(AgentViewEvent::OpenFile(path.clone()));
            cx.stop_propagation();
        }))
        .child(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .text_color(bt.text_muted)
                .truncate()
                .child(label),
        )
        .child(
            bicons::icon(glyph::ExternalLink)
                .size(px(11.0))
                .text_color(bt.text_faint),
        )
        .into_any_element()
}

// ── Completion Popover (@file & /slash) ────────────────────────────────────

fn render_completion_popover(
    candidates: &[CompletionCandidate],
    selected_idx: usize,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let rows = candidates.iter().enumerate().map(|(i, candidate)| {
        let is_selected = i == selected_idx;
        let cand_for_click = candidate.clone();

        let base = popover::menu_row(bt, is_selected, None)
            .id(SharedString::from(format!("agent-comp-{pane_key}-{i}")))
            .w_full()
            .justify_between()
            .when(!is_selected, |row| row.hover(move |s| s.bg(hover_bg)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept_completion(&cand_for_click, true, window, cx);
                cx.stop_propagation();
            }));

        match &candidate.kind {
            CompletionKind::Slash {
                command,
                description,
            } => base
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(command.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(description.clone()),
                ),
            CompletionKind::File { rel_path } => base.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        bicons::icon(glyph::FileText)
                            .size(px(12.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(bt.text)
                            .truncate()
                            .child(rel_path.clone()),
                    ),
            ),
        }
    });

    div()
        .w_full()
        .occlude()
        .rounded(px(11.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border)
        .shadow(frame_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(("agent-comp-scroll", pane_key))
                .max_h(px(240.0))
                .overflow_y_scroll()
                .p(px(4.0))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .children(rows),
        )
        .into_any_element()
}

// ── Pure Helper Functions (Transcript, Folding, Context, Pi Formatting) ────

fn transcript_tail_len(items: &[TranscriptItem]) -> usize {
    match items.last() {
        Some(TranscriptItem::AssistantText { text, .. })
        | Some(TranscriptItem::Thinking { text, .. })
        | Some(TranscriptItem::UserPrompt { text, .. })
        | Some(TranscriptItem::SystemNotice { text, .. }) => text.len(),
        Some(TranscriptItem::IrcMessage { body, .. }) => body.len(),
        Some(TranscriptItem::ToolCall {
            summary,
            input,
            output,
            ..
        }) => summary.len() + input.len() + output.as_ref().map_or(0, String::len),
        None => 0,
    }
}

fn extract_session_preview(items: &[TranscriptItem]) -> String {
    for item in items.iter().rev() {
        if let TranscriptItem::AssistantText { text, .. } = item {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return truncate_preview_chars(trimmed, 120);
            }
        }
    }
    for item in items {
        if let TranscriptItem::UserPrompt { text, .. } = item {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return truncate_preview_chars(trimmed, 120);
            }
        }
    }
    String::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TranscriptRenderEntry {
    Single(usize),
    GroupedFileReads {
        group_key: Uuid,
        indices: Vec<usize>,
        total_duration_ms: u64,
        expanded: bool,
    },
    FoldedToolRun {
        group_key: Uuid,
        indices: Vec<usize>,
        category_counts: Vec<(ToolCategory, usize)>,
        total_duration_ms: u64,
        expanded: bool,
    },
}

impl TranscriptRenderEntry {
    fn visible_indices(&self) -> &[usize] {
        match self {
            Self::Single(idx) => std::slice::from_ref(idx),
            Self::GroupedFileReads { indices, expanded: true, .. }
            | Self::FoldedToolRun { indices, expanded: true, .. } => indices,
            _ => &[],
        }
    }
}

fn hide_tool_item(item: &TranscriptItem, mode: AgentToolDisplayMode) -> bool {
    let TranscriptItem::ToolCall { name, status, .. } = item else {
        return false;
    };
    match mode {
        AgentToolDisplayMode::Hidden => true,
        AgentToolDisplayMode::Verbose => false,
        AgentToolDisplayMode::TernInline | AgentToolDisplayMode::Compact => {
            *status == ToolCallStatus::Succeeded && name.trim().eq_ignore_ascii_case("codemode")
        }
    }
}

fn is_thinking_effective_collapsed(collapsed: bool, visibility: ThinkingVisibility) -> bool {
    match visibility {
        ThinkingVisibility::Expanded => !collapsed,
        ThinkingVisibility::Collapsed | ThinkingVisibility::Hidden => collapsed,
    }
}

fn is_foldable_tool_item(item: &TranscriptItem) -> bool {
    let TranscriptItem::ToolCall {
        name,
        summary,
        input,
        output,
        status: ToolCallStatus::Succeeded,
        collapsed: true,
        ..
    } = item
    else {
        return false;
    };
    parse_artifact_tool_call(name, summary, input, output.as_deref()).is_none()
}

fn is_groupable_file_read_item(snap: &AgentTranscriptState, item: &TranscriptItem) -> bool {
    let TranscriptItem::ToolCall {
        id,
        name,
        status: ToolCallStatus::Succeeded,
        collapsed: true,
        ..
    } = item
    else {
        return false;
    };
    snap.tool_metadata
        .get(id)
        .map_or_else(|| term_core::classify_tool_category(name), |meta| meta.category)
        == ToolCategory::Read
}

fn tally_tool_categories(
    snap: &AgentTranscriptState,
    indices: &[usize],
) -> (Vec<(ToolCategory, usize)>, u64) {
    const ORDER: &[ToolCategory] = &[
        ToolCategory::Read,
        ToolCategory::Search,
        ToolCategory::Edit,
        ToolCategory::Bash,
        ToolCategory::Web,
        ToolCategory::Mcp,
        ToolCategory::Subagent,
        ToolCategory::Plan,
        ToolCategory::Other,
    ];
    let mut counts = [0usize; 9];
    let mut total_ms = 0u64;
    for &idx in indices {
        if let Some(item) = snap.items.get(idx) {
            let meta = snap.tool_metadata.get(&item.id());
            let category = match (meta, item) {
                (Some(meta), _) => meta.category,
                (None, TranscriptItem::ToolCall { name, .. }) => term_core::classify_tool_category(name),
                _ => ToolCategory::Other,
            };
            if let Some(pos) = ORDER.iter().position(|c| *c == category) {
                counts[pos] += 1;
            }
            if let TranscriptItem::ToolCall { duration_ms, .. } = item {
                let elapsed = duration_ms.or_else(|| meta.and_then(|m| m.duration_ms));
                total_ms = total_ms.saturating_add(elapsed.unwrap_or(0));
            }
        }
    }
    let tallied = ORDER
        .iter()
        .copied()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .collect();
    (tallied, total_ms)
}

#[cfg(test)]
fn group_transcript_entries(
    snap: &AgentTranscriptState,
    auto_fold: bool,
    force_expand_all: bool,
    expanded_groups: &HashSet<Uuid>,
    thinking_visibility: ThinkingVisibility,
) -> Vec<TranscriptRenderEntry> {
    group_transcript_entries_with_surface(
        snap,
        auto_fold,
        force_expand_all,
        expanded_groups,
        thinking_visibility,
        true,
        AgentToolDisplayMode::TernInline,
    )
}

fn effective_auto_fold_tools(
    cfg: &AgentHarnessSettings,
    surface: &AgentSurfaceConfig,
) -> bool {
    match surface.tool_display_mode {
        AgentToolDisplayMode::Verbose | AgentToolDisplayMode::Hidden => false,
        AgentToolDisplayMode::Compact => true,
        AgentToolDisplayMode::TernInline => cfg.auto_fold_tools,
    }
}

fn group_transcript_entries_with_surface(
    snap: &AgentTranscriptState,
    auto_fold: bool,
    force_expand_all: bool,
    expanded_groups: &HashSet<Uuid>,
    thinking_visibility: ThinkingVisibility,
    group_file_reads: bool,
    tool_display_mode: AgentToolDisplayMode,
) -> Vec<TranscriptRenderEntry> {
    let mut out = Vec::new();
    let items = &snap.items;
    // Keep the running turn stable across tool results and mid-turn steers.
    let fold_before = if snap.status == AgentRunStatus::Running {
        let started = snap.run_started_ms.unwrap_or(0);
        items.iter().position(|item| matches!(item,
            TranscriptItem::ToolCall { started_ms, .. } if *started_ms >= started
        )).unwrap_or(items.len())
    } else {
        items.len()
    };
    let mut i = 0usize;

    while i < items.len() {
        let item = &items[i];
        if matches!(item, TranscriptItem::Thinking { .. })
            && thinking_visibility == ThinkingVisibility::Hidden
        {
            i += 1;
            continue;
        }
        if hide_tool_item(item, tool_display_mode) {
            i += 1;
            continue;
        }

        if i >= fold_before {
            out.push(TranscriptRenderEntry::Single(i));
            i += 1;
            continue;
        }

        if group_file_reads
            && tool_display_mode != AgentToolDisplayMode::Verbose
            && is_groupable_file_read_item(snap, item)
        {
            let start = i;
            let mut j = i + 1;
            while j < fold_before
                && !hide_tool_item(&items[j], tool_display_mode)
                && is_groupable_file_read_item(snap, &items[j])
            {
                j += 1;
            }
            if j - start >= 2 {
                let group_key = items[start].id();
                let expanded = force_expand_all || expanded_groups.contains(&group_key);
                let indices: Vec<usize> = (start..j).collect();
                let (_, total_duration_ms) = tally_tool_categories(snap, &indices);
                out.push(TranscriptRenderEntry::GroupedFileReads {
                    group_key,
                    indices,
                    total_duration_ms,
                    expanded,
                });
                i = j;
                continue;
            }
        }

        if auto_fold && is_foldable_tool_item(item) {
            let start = i;
            i += 1;
            while i < fold_before
                && !hide_tool_item(&items[i], tool_display_mode)
                && is_foldable_tool_item(&items[i])
            {
                i += 1;
            }
            let run_len = i - start;
            if run_len >= 2 {
                let group_key = items[start].id();
                let expanded = force_expand_all || expanded_groups.contains(&group_key);
                let indices: Vec<usize> = (start..i).collect();
                let (category_counts, total_duration_ms) = tally_tool_categories(snap, &indices);
                out.push(TranscriptRenderEntry::FoldedToolRun {
                    group_key,
                    indices,
                    category_counts,
                    total_duration_ms,
                    expanded,
                });
            } else {
                out.push(TranscriptRenderEntry::Single(start));
            }
            continue;
        }

        out.push(TranscriptRenderEntry::Single(i));
        i += 1;
    }

    out
}

fn tool_category_plural_label(category: ToolCategory, count: usize) -> &'static str {
    match (category, count == 1) {
        (ToolCategory::Read, true) => "read",
        (ToolCategory::Read, false) => "reads",
        (ToolCategory::Edit, true) => "edit",
        (ToolCategory::Edit, false) => "edits",
        (ToolCategory::Bash, _) => "bash",
        (ToolCategory::Search, true) => "search",
        (ToolCategory::Search, false) => "searches",
        (ToolCategory::Web, _) => "web",
        (ToolCategory::Mcp, _) => "mcp",
        (ToolCategory::Subagent, true) => "subagent",
        (ToolCategory::Subagent, false) => "subagents",
        (ToolCategory::Plan, true) => "plan",
        (ToolCategory::Plan, false) => "plans",
        (ToolCategory::Other, true) => "tool",
        (ToolCategory::Other, false) => "tools",
    }
}

fn format_folded_tool_summary(total: usize, counts: &[(ToolCategory, usize)]) -> String {
    let mut parts = Vec::with_capacity(counts.len() + 1);
    parts.push(format!(
        "{total} tool {}",
        if total == 1 { "call" } else { "calls" }
    ));
    for &(cat, count) in counts {
        if count > 0 {
            parts.push(format!("{count} {}", tool_category_plural_label(cat, count)));
        }
    }
    parts.join(" · ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextMeterTone {
    Healthy,
    Warning,
    Critical,
}

#[cfg_attr(not(test), allow(dead_code))]
fn classify_context_meter_tone(ratio: f32) -> ContextMeterTone {
    if ratio > 0.90 {
        ContextMeterTone::Critical
    } else if ratio > 0.70 {
        ContextMeterTone::Warning
    } else {
        ContextMeterTone::Healthy
    }
}

fn context_ring_tone_bucket(ratio: f32) -> ContextMeterTone {
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped >= 0.90 {
        ContextMeterTone::Critical
    } else if clamped >= 0.70 {
        ContextMeterTone::Warning
    } else {
        ContextMeterTone::Healthy
    }
}

fn should_skip_empty_assistant_item(item: &TranscriptItem, is_streaming: bool) -> bool {
    !is_streaming
        && matches!(
            item,
            TranscriptItem::AssistantText { text, .. } if text.trim().is_empty()
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptRowKind {
    UserPrompt,
    Tool,
    ProseOrOther,
}

fn transcript_row_gap_px(
    prev: TranscriptRowKind,
    curr: TranscriptRowKind,
    density: AgentLayoutDensity,
) -> f32 {
    if curr == TranscriptRowKind::UserPrompt {
        return match density {
            AgentLayoutDensity::Compact => 18.0,
            AgentLayoutDensity::Balanced => 22.0,
            AgentLayoutDensity::Comfortable => 26.0,
        };
    }
    if prev == TranscriptRowKind::Tool && curr == TranscriptRowKind::Tool {
        return match density {
            AgentLayoutDensity::Compact => 2.5,
            AgentLayoutDensity::Balanced => 4.0,
            AgentLayoutDensity::Comfortable => 5.0,
        };
    }
    if (prev == TranscriptRowKind::Tool) != (curr == TranscriptRowKind::Tool) {
        return match density {
            AgentLayoutDensity::Compact => 8.0,
            AgentLayoutDensity::Balanced => 12.0,
            AgentLayoutDensity::Comfortable => 14.0,
        };
    }
    match density {
        AgentLayoutDensity::Compact => 6.0,
        AgentLayoutDensity::Balanced => 10.0,
        AgentLayoutDensity::Comfortable => 14.0,
    }
}

fn tool_step_tone(category: ToolCategory, bt: &BezelTheme) -> Hsla {
    let is_dark = bt.appearance.is_dark();
    match category {
        ToolCategory::Bash => {
            if is_dark {
                gpui::rgb(0xe2b86b).into()
            } else {
                gpui::rgb(0xb45309).into()
            }
        }
        ToolCategory::Read | ToolCategory::Search => {
            if is_dark {
                gpui::rgb(0x6cb6ff).into()
            } else {
                gpui::rgb(0x2563eb).into()
            }
        }
        ToolCategory::Edit => {
            if is_dark {
                gpui::rgb(0x4fd1c5).into()
            } else {
                gpui::rgb(0x0d9488).into()
            }
        }
        ToolCategory::Subagent
        | ToolCategory::Mcp
        | ToolCategory::Plan
        | ToolCategory::Web
        | ToolCategory::Other => {
            if is_dark {
                gpui::rgb(0xb794f4).into()
            } else {
                gpui::rgb(0x7c3aed).into()
            }
        }
    }
}

fn tool_category_glyph(category: ToolCategory, name: &str) -> &'static [u8] {
    let lower = name.to_ascii_lowercase();
    match category {
        ToolCategory::Bash => glyph::Terminal,
        ToolCategory::Read => glyph::FileText,
        ToolCategory::Search => glyph::Search,
        ToolCategory::Edit => {
            if lower.contains("write") || lower.contains("create") {
                glyph::FilePlus
            } else {
                glyph::Pencil
            }
        }
        ToolCategory::Web => glyph::Globe,
        ToolCategory::Mcp => glyph::Plug,
        ToolCategory::Subagent => glyph::Bot,
        ToolCategory::Plan => glyph::ListChecks,
        ToolCategory::Other => glyph::Wrench,
    }
}

fn diff_stat_counts(meta: &ToolCallMetadata, output: Option<&str>) -> Option<(usize, usize)> {
    if let Some(ref diff) = meta.inline_diff {
        if diff.additions > 0 || diff.deletions > 0 {
            return Some((diff.additions, diff.deletions));
        }
        let parsed = parse_inline_unified_diff_lines(&diff.unified_diff);
        let add = parsed
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count();
        let del = parsed
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count();
        if add > 0 || del > 0 {
            return Some((add, del));
        }
    }
    if meta.category == ToolCategory::Edit
        && let Some(raw) = output
        && (raw.contains("@@") || (raw.contains("--- ") && raw.contains("+++ ")))
    {
        let parsed = parse_inline_unified_diff_lines(raw);
        let add = parsed
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count();
        let del = parsed
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count();
        if add > 0 || del > 0 {
            return Some((add, del));
        }
    }
    None
}

fn effort_accent_color(thinking: PiThinkingLevel, bt: &BezelTheme) -> Hsla {
    let is_dark = bt.appearance.is_dark();
    match thinking {
        PiThinkingLevel::Off => bt.border_strong,
        PiThinkingLevel::Minimal => {
            if is_dark {
                gpui::rgb(0x38bdf8).into()
            } else {
                gpui::rgb(0x0284c7).into()
            }
        }
        PiThinkingLevel::Low => {
            if is_dark {
                gpui::rgb(0x4fd1c5).into()
            } else {
                gpui::rgb(0x0d9488).into()
            }
        }
        PiThinkingLevel::Medium => bt.accent,
        PiThinkingLevel::High => {
            if is_dark {
                gpui::rgb(0xf59e0b).into()
            } else {
                gpui::rgb(0xd97706).into()
            }
        }
        PiThinkingLevel::XHigh | PiThinkingLevel::Max => {
            if is_dark {
                gpui::rgb(0xfb7185).into()
            } else {
                gpui::rgb(0xe11d48).into()
            }
        }
    }
}

fn render_transcript_bottom_fade(root_bg: Hsla) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(32.0))
        .bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(root_bg.opacity(0.0), 0.0),
            gpui::linear_color_stop(root_bg, 1.0),
        ))
        .into_any_element()
}

fn render_context_usage_ring(
    ratio: f32,
    track_color: Hsla,
    color_blind_mode: bool,
    bt: &BezelTheme,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let clamped = ratio.clamp(0.0, 1.0);
    let arc_color: Hsla = match context_ring_tone_bucket(clamped) {
        ContextMeterTone::Critical => {
            if is_dark {
                gpui::rgb(0xf43f5e).into()
            } else {
                bt.danger
            }
        }
        ContextMeterTone::Warning => {
            if is_dark {
                gpui::rgb(0xf59e0b).into()
            } else {
                bt.warning
            }
        }
        ContextMeterTone::Healthy => {
            if color_blind_mode {
                gpui::rgb(0x38bdf8).into()
            } else if is_dark {
                gpui::rgb(0x5eb878).into()
            } else {
                bt.success
            }
        }
    };

    render_progress_ring(clamped, track_color, arc_color)
}

fn render_progress_ring(ratio: f32, track_color: Hsla, arc_color: Hsla) -> AnyElement {
    let clamped = ratio.clamp(0.0, 1.0);
    canvas(
        |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let stroke_w = (2.0 * crate::theme::app_zoom()).clamp(1.2, 4.0);
            let radius = (w.min(h) * 0.5 - stroke_w).max(2.0);
            let cx = bounds.origin.x + gpui::px(w * 0.5);
            let cy = bounds.origin.y + gpui::px(h * 0.5);
            let start_angle = -std::f32::consts::FRAC_PI_2;

            // Background ring track
            let track_steps = 32usize;
            let mut track_builder =
                PathBuilder::stroke(gpui::px(stroke_w)).with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: stroke_w,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                }));
            for i in 0..track_steps {
                let theta = start_angle
                    + std::f32::consts::TAU * (i as f32 / track_steps as f32);
                let pt = point(
                    cx + gpui::px(radius * theta.cos()),
                    cy + gpui::px(radius * theta.sin()),
                );
                if i == 0 {
                    track_builder.move_to(pt);
                } else {
                    track_builder.line_to(pt);
                }
            }
            track_builder.close();
            if let Ok(path) = track_builder.build() {
                window.paint_path(path, track_color);
            }

            // Progress arc
            if clamped > 0.004 {
                let sweep = clamped.clamp(0.03, 1.0) * std::f32::consts::TAU;
                let arc_steps = ((sweep / std::f32::consts::TAU) * 32.0).ceil().max(3.0) as usize;
                let mut arc_builder = PathBuilder::stroke(gpui::px(stroke_w)).with_style(
                    PathStyle::Stroke(StrokeOptions {
                        line_width: stroke_w,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }),
                );
                for i in 0..=arc_steps {
                    let theta = start_angle + sweep * (i as f32 / arc_steps as f32);
                    let pt = point(
                        cx + gpui::px(radius * theta.cos()),
                        cy + gpui::px(radius * theta.sin()),
                    );
                    if i == 0 {
                        arc_builder.move_to(pt);
                    } else {
                        arc_builder.line_to(pt);
                    }
                }
                if clamped >= 0.999 {
                    arc_builder.close();
                }
                if let Ok(path) = arc_builder.build() {
                    window.paint_path(path, arc_color);
                }
            }
        },
    )
    .size(px(16.0))
    .flex_none()
    .into_any_element()
}

fn context_tokens_used(snap: &AgentTranscriptState) -> u64 {
    let structured_total = snap.token_usage.total_context_tokens();
    let legacy_total = snap
        .last_tokens_in
        .unwrap_or(0)
        .saturating_add(snap.last_tokens_out.unwrap_or(0));
    structured_total.max(legacy_total)
}

fn effective_cost_usd(snap: &AgentTranscriptState) -> Option<f64> {
    if snap.token_usage.cost_usd > 0.0 {
        Some(snap.token_usage.cost_usd)
    } else {
        snap.total_cost_usd.filter(|c| *c > 0.0)
    }
}

fn sanitize_usd(cost_usd: f64) -> f64 {
    if cost_usd.is_finite() && cost_usd > 0.0 {
        cost_usd
    } else {
        0.0
    }
}

fn format_composer_cost_parts(main_usd: f64, subagent_usd: f64) -> (String, String) {
    let main = sanitize_usd(main_usd);
    let sub = sanitize_usd(subagent_usd);
    (format!("${main:.2}"), format!("(${sub:.2})"))
}

fn format_cost_pill_tooltip(main_usd: f64, subagent_usd: f64, subagent_count: usize) -> String {
    let main = sanitize_usd(main_usd);
    let sub = sanitize_usd(subagent_usd);
    let total = main + sub;
    if subagent_count > 0 {
        format!(
            "Main: ${main:.2} · Subagents ({subagent_count}): ${sub:.2} · Total: ${total:.2} · Usage (/usage)"
        )
    } else {
        format!("Main: ${main:.2} · Subagents: ${sub:.2} · Total: ${total:.2} · Usage (/usage)")
    }
}

/// Picks the workers shown in the inline "waiting on ..." card: every running worker plus
/// finished siblings of the same `task` batch, so the card can read `waiting on 1 of 2 jobs`.
fn select_wait_batch_workers(workers: &[AgentSubagentSummary]) -> Vec<&AgentSubagentSummary> {
    let batch_parents: HashSet<&str> = workers
        .iter()
        .filter(|w| w.status == ToolCallStatus::Running)
        .filter_map(|w| w.parent_tool_call_id.as_deref())
        .collect();
    workers
        .iter()
        .filter(|w| {
            w.status == ToolCallStatus::Running
                || w
                    .parent_tool_call_id
                    .as_deref()
                    .is_some_and(|p| batch_parents.contains(p))
        })
        .collect()
}

fn render_compact_workers(
    workers: &[&AgentSubagentSummary],
    inspected: Option<&str>,
    pane_key: u64,
    now_ms: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    div()
        .id(("compact-worker-list", pane_key))
        .w_full()
        .min_w_0()
        .max_h(px(102.0))
        .overflow_y_scroll()
        .rounded(px(9.0))
        .border_1()
        .border_color(bt.border)
        .children(workers.iter().map(|worker| {
            let id = worker.id.clone();
            let selected = inspected == Some(id.as_str());
            let tone = worker_status_dot_color(worker.status, bt);
            let glyph = if worker.kind == AgentWorkerKind::BackgroundJob {
                glyph::Terminal
            } else {
                glyph::Sparkles
            };
            let activity = worker_activity(worker);
            let status = worker_status_label(worker);
            let detail = if worker.status == ToolCallStatus::Running {
                worker.metric_headline.clone().unwrap_or(activity)
            } else {
                format!("{status} · {activity}")
            };
            let time = format_worker_elapsed(worker.effective_duration_ms(now_ms));
            let badge = worker
                .progress_pct
                .map(|pct| format!("{pct}% · {time}"))
                .unwrap_or(time);
            div()
                .id(("compact-worker", worker_stable_hash(pane_key, 0xACE, &id)))
                .w_full()
                .min_w_0()
                .h(px(49.0))
                .px(px(10.0))
                .flex()
                .gap(px(8.0))
                .items_center()
                .cursor_pointer()
                .when(selected, |d| d.bg(bt.element_active))
                .hover(|s| s.bg(bt.element_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_inspect_worker(id.clone(), cx);
                    cx.stop_propagation();
                }))
                .child(
                    bicons::icon(glyph)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(tone),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(bt.text)
                                .child(worker.display_name().to_string()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(if worker.status == ToolCallStatus::Failed {
                                    tone
                                } else {
                                    bt.text_muted
                                })
                                .child(detail),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .child(badge),
                )
        }))
        .into_any_element()
}

fn follows_worker_tail(max_scroll: f32, offset: f32) -> bool {
    // GPUI offsets are negative. Allow one output line of rounding and layout movement.
    max_scroll + offset <= 18.0
}

fn job_output_title(running: bool, lines: usize) -> String {
    let label = if running { "Live output" } else { "Output" };
    match lines {
        0 => label.to_string(),
        1 => format!("{label} · 1 line"),
        _ => format!("{label} · {lines} lines"),
    }
}

fn worker_summary(workers: &[AgentSubagentSummary]) -> String {
    let mut counts = [0usize; 4];
    for w in workers {
        counts[match w.status {
            ToolCallStatus::Running if w.kind == AgentWorkerKind::Subagent => 0,
            ToolCallStatus::Running => 1,
            ToolCallStatus::Succeeded => 2,
            ToolCallStatus::Failed => 3,
        }] += 1;
    }
    let mut labels = Vec::new();
    for (count, noun) in counts.into_iter().zip(["agent", "job", "done", "failed"]) {
        if count > 0 {
            let suffix = match noun {
                "agent" | "job" if count == 1 => " running",
                "agent" | "job" => "s running",
                _ => "",
            };
            labels.push(format!("{count} {noun}{suffix}"));
        }
    }
    labels.join(" · ")
}

fn worker_status_label(worker: &AgentSubagentSummary) -> String {
    let status = match worker.status {
        ToolCallStatus::Running => "Running",
        ToolCallStatus::Succeeded => "Done",
        ToolCallStatus::Failed => "Failed",
    };
    if let Some(code) = worker.exit_code {
        format!("{status} · exit {code}")
    } else if worker.step_count > 0 {
        let plural = if worker.step_count == 1 { "" } else { "s" };
        format!("{status} · {} step{plural}", worker.step_count)
    } else {
        status.to_string()
    }
}

fn worker_activity(worker: &AgentSubagentSummary) -> String {
    let tool = worker
        .current_tool
        .as_deref()
        .filter(|_| worker.status == ToolCallStatus::Running);
    let line = tool
        .or_else(|| {
            worker
                .output_log
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
        })
        .or(worker.preview.as_deref())
        .or(worker.prompt.as_deref())
        .unwrap_or("Waiting for output");
    truncate_preview_chars(line.trim().lines().next().unwrap_or_default(), 120)
}

fn format_worker_cost_compact(cost_usd: f64) -> String {
    let c = sanitize_usd(cost_usd);
    if c == 0.0 {
        "$0.00".to_string()
    } else if c < 0.01 {
        format!("${c:.3}")
    } else {
        format!("${c:.2}")
    }
}

fn compact_window_num(n: u64) -> String {
    if n >= 1_000_000 {
        if n.is_multiple_of(1_000_000) {
            format!("{}M", n / 1_000_000)
        } else {
            format!("{:.1}M", n as f64 / 1_000_000.0)
        }
    } else if n >= 1_000 {
        if n.is_multiple_of(1_000) {
            format!("{}k", n / 1_000)
        } else {
            format!("{:.1}k", n as f64 / 1_000.0)
        }
    } else {
        n.to_string()
    }
}

fn compact_window_num_upper(n: u64) -> String {
    if n >= 1_000_000 {
        if n.is_multiple_of(1_000_000) {
            format!("{}M", n / 1_000_000)
        } else {
            format!("{:.1}M", n as f64 / 1_000_000.0)
        }
    } else if n >= 1_000 {
        if n.is_multiple_of(1_000) {
            format!("{}K", n / 1_000)
        } else {
            format!("{:.1}K", n as f64 / 1_000.0)
        }
    } else {
        n.to_string()
    }
}

fn effort_for_pi_thinking(level: PiThinkingLevel) -> AgentEffort {
    match level {
        PiThinkingLevel::Off | PiThinkingLevel::Minimal | PiThinkingLevel::Low => AgentEffort::Low,
        PiThinkingLevel::Medium => AgentEffort::Medium,
        PiThinkingLevel::High => AgentEffort::High,
        PiThinkingLevel::XHigh | PiThinkingLevel::Max => AgentEffort::XHigh,
    }
}

fn format_updated_ago(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1_000;
    if secs < 5 {
        "Just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else {
        format!("{}m ago", secs / 60)
    }
}

fn is_shell_or_eval_tool(name: &str, category: ToolCategory) -> bool {
    if category == ToolCategory::Bash {
        return true;
    }
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "eval" | "python" | "py" | "js" | "node" | "ts" | "sh" | "zsh" | "shell" | "bash"
    )
}

fn detect_shell_lang_badge(name: &str, command: &str) -> &'static str {
    let lower_name = name.trim().to_ascii_lowercase();
    let lower_cmd = command.trim().to_ascii_lowercase();
    if lower_name.contains("py") || lower_cmd.starts_with("python") {
        "py"
    } else if lower_name == "js"
        || lower_name == "node"
        || lower_name == "ts"
        || lower_cmd.starts_with("node ")
        || lower_cmd.starts_with("bun ")
    {
        "js"
    } else if lower_name == "eval" {
        "eval"
    } else {
        "sh"
    }
}

fn extract_shell_description(summary: &str, input: &str, command: &str) -> Option<String> {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(input) {
        for key in ["description", "label", "intent", "title"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() && trimmed != command {
                    return Some(truncate_preview_chars(trimmed, 80));
                }
            }
        }
    }
    let sum = summary.trim();
    if !sum.is_empty() && sum != command && !command.starts_with(sum) {
        return Some(truncate_preview_chars(sum, 80));
    }
    None
}

fn truncate_lines_with_remaining(text: &str, max_lines: usize) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return (text.to_string(), 0);
    }
    let hidden = lines.len().saturating_sub(max_lines);
    let head = lines[..max_lines].join("\n");
    (head, hidden)
}

#[cfg_attr(not(test), allow(dead_code))]
fn format_context_meter_label(used: u64, window: u64) -> String {
    let safe_window = window.max(1);
    let pct = (((used as f64) / (safe_window as f64)) * 100.0)
        .clamp(0.0, 100.0)
        .round() as u32;
    format!(
        "{} / {} · {}%",
        compact_num(used),
        compact_window_num(safe_window),
        pct
    )
}

fn format_provider_handoff_context(
    from: AgentBackend,
    to: AgentBackend,
    items: &[TranscriptItem],
) -> String {
    let recap = build_thread_recap(items);
    let mut out = format!(
        "[Handoff Context from {} -> {}]\n",
        from.display_name(),
        to.display_name()
    );
    if !recap.goal.is_empty() {
        out.push_str(&format!(
            "Goal: {}\n",
            truncate_preview_chars(&recap.goal, 220)
        ));
    }
    if !recap.files_touched.is_empty() {
        let shown: Vec<&str> = recap
            .files_touched
            .iter()
            .take(8)
            .map(String::as_str)
            .collect();
        out.push_str(&format!("Files touched: {}\n", shown.join(", ")));
    }
    if !recap.key_takeaways.is_empty() {
        out.push_str("Progress summary:\n");
        for point in recap.key_takeaways.iter().take(4) {
            out.push_str(&format!("- {}\n", truncate_preview_chars(point, 180)));
        }
    }
    out.push_str("Continue from this context:");
    out
}

#[allow(dead_code)]
fn extract_at_file_mentions(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for raw_token in text.split_whitespace() {
        let Some(after_at) = raw_token.strip_prefix('@') else {
            continue;
        };
        let cleaned = after_at.trim_matches(|c: char| {
            matches!(c, ',' | ';' | ':' | ')' | ']' | '}' | '"' | '\'' | '`')
        });
        if cleaned.is_empty() || cleaned.contains('@') {
            continue;
        }
        if cleaned.contains('/') || cleaned.contains('.') {
            let owned = cleaned.to_string();
            if seen.insert(owned.clone()) {
                files.push(owned);
            }
        }
    }
    files
}

fn resolve_workspace_path(cwd: &Path, raw_path: &str) -> PathBuf {
    let trimmed = raw_path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    let candidate = PathBuf::from(trimmed);
    if candidate.is_absolute() {
        candidate
    } else {
        cwd.join(candidate)
    }
}

fn extract_bash_command(summary: &str, input: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(input) {
        for key in ["command", "cmd", "script"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    let s = summary.trim();
    if !s.is_empty() {
        return s.to_string();
    }
    let raw = input.trim();
    if !raw.is_empty() {
        return truncate_preview_chars(raw, 140);
    }
    "shell command".to_string()
}

fn parse_mcp_tool_parts(name: &str) -> (Option<String>, String) {
    let trimmed = name.trim();
    if let Some(rest) = trimmed
        .strip_prefix("mcp__")
        .or_else(|| trimmed.strip_prefix("MCP__"))
        && let Some((server, tool)) = rest.split_once("__")
        && !server.is_empty()
        && !tool.is_empty()
    {
        return (Some(server.to_string()), tool.to_string());
    }
    (None, trimmed.to_string())
}

fn format_read_search_preview(category: ToolCategory, output: Option<&str>) -> Option<String> {
    let out = output?.trim();
    if out.is_empty() {
        return None;
    }
    let line_count = out.lines().count();
    match category {
        ToolCategory::Read => Some(format!(
            "{line_count} {}",
            if line_count == 1 { "line" } else { "lines" }
        )),
        ToolCategory::Search => Some(format!(
            "{line_count} {}",
            if line_count == 1 { "match" } else { "matches" }
        )),
        _ => None,
    }
}

fn truncate_tool_output(output: Option<&str>, max_chars: usize) -> Option<String> {
    let out = output.filter(|s| !s.is_empty())?;
    if out.chars().count() > max_chars {
        let head: String = out.chars().take(max_chars).collect();
        Some(format!("{head}… (truncated)"))
    } else {
        Some(out.to_string())
    }
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

fn select_context_hud_configs(entries: &[DiscoveredAgentConfig]) -> Vec<(String, PathBuf)> {
    let mut matching: Vec<&DiscoveredAgentConfig> = entries
        .iter()
        .filter(|e| {
            e.exists
                && matches!(
                    e.kind,
                    AgentConfigKind::Instructions
                        | AgentConfigKind::PiSettings
                        | AgentConfigKind::OmpConfig
                        | AgentConfigKind::ClaudeSettings
                )
        })
        .collect();

    matching.sort_by_key(|e| match (e.scope, e.kind) {
        (AgentConfigScope::Project, AgentConfigKind::Instructions) => 0u8,
        (AgentConfigScope::Project, AgentConfigKind::PiSettings) => 1u8,
        (AgentConfigScope::Project, AgentConfigKind::OmpConfig) => 2u8,
        (AgentConfigScope::Project, AgentConfigKind::ClaudeSettings) => 3u8,
        (AgentConfigScope::Project, AgentConfigKind::McpConfig) => 4u8,
        (AgentConfigScope::Global, AgentConfigKind::Instructions) => 5u8,
        (AgentConfigScope::Global, AgentConfigKind::PiSettings) => 6u8,
        (AgentConfigScope::Global, AgentConfigKind::OmpConfig) => 7u8,
        (AgentConfigScope::Global, AgentConfigKind::ClaudeSettings) => 8u8,
        (AgentConfigScope::Global, AgentConfigKind::McpConfig) => 9u8,
    });

    matching
        .into_iter()
        .take(4)
        .map(|e| {
            let short_label = match e.kind {
                AgentConfigKind::Instructions => e.label.clone(),
                AgentConfigKind::PiSettings => {
                    if e.scope == AgentConfigScope::Project {
                        ".pi/settings.json".to_string()
                    } else {
                        "~/.pi/settings".to_string()
                    }
                }
                AgentConfigKind::OmpConfig => {
                    if e.scope == AgentConfigScope::Project {
                        ".omp/config.yml".to_string()
                    } else {
                        "~/.omp/config".to_string()
                    }
                }
                AgentConfigKind::ClaudeSettings => {
                    if e.scope == AgentConfigScope::Project {
                        ".claude/settings".to_string()
                    } else {
                        "~/.claude/settings".to_string()
                    }
                }
                AgentConfigKind::McpConfig => ".mcp.json".to_string(),
            };
            (short_label, e.path.clone())
        })
        .collect()
}

fn shorten_home(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn compact_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn add_runtime_commands(
    text: &str,
    cfg: &AgentHarnessSettings,
    mode: AgentMode,
    running: bool,
    candidates: &mut Vec<CompletionCandidate>,
) {
    let query = text.trim_start();
    if query.chars().any(char::is_whitespace) {
        return;
    }
    let enabled = |id| term_core::is_emu_extension_enabled(id, &cfg.emu_extensions_disabled);
    let mut add = |command: &str, description: &str| {
        if command.starts_with(query) {
            candidates.push(CompletionCandidate {
                kind: CompletionKind::Slash {
                    command: command.to_owned(),
                    description: description.to_owned(),
                },
                insert_value: format!("{command} "),
                run_on_enter: false,
            });
        }
    };
    if enabled("emu-btw") {
        add("/ask", "Ask a separate question without steering the agent");
    }
    if cfg.pi.tasks.goal_mode && enabled("emu-goal") {
        if !running && mode != AgentMode::Plan {
            add("/build", "Start a goal and verify the result");
        }
        add("/goal", "View, pause, resume or clear the current goal");
    }
}

fn add_skill_completions(
    text: &str,
    skills: &[(String, String)],
    candidates: &mut Vec<CompletionCandidate>,
) {
    let Some(query) = text.trim_start().strip_prefix('/') else {
        return;
    };
    if query.chars().any(char::is_whitespace) {
        return;
    }
    let query = query.to_lowercase();
    let mut matches = Vec::new();
    for (name, description) in skills {
        let lower = name.to_lowercase();
        if !lower.starts_with(&query) && !format!("skill:{lower}").starts_with(&query) {
            continue;
        }
        let command = format!("/skill:{name}");
        matches.push(CompletionCandidate {
            insert_value: format!("{command} "),
            kind: CompletionKind::Slash {
                command,
                description: description.clone(),
            },
            run_on_enter: false,
        });
    }
    // Make skills discoverable on bare slash without displacing the default action.
    if query.is_empty() && !matches.is_empty() {
        candidates.insert(2.min(candidates.len()), matches.remove(0));
    }
    candidates.extend(matches);
}

fn compute_completion_candidates(
    text: &str,
    workspace_files: &[String],
) -> Vec<CompletionCandidate> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('/') && !trimmed.chars().any(char::is_whitespace) {
        let query = trimmed.to_lowercase();
        return SLASH_COMMANDS
            .iter()
            .filter(|(cmd, _, _)| cmd.trim().starts_with(&query))
            .map(|(cmd, desc, run_on_enter)| CompletionCandidate {
                kind: CompletionKind::Slash {
                    command: cmd.trim().to_owned(),
                    description: (*desc).to_owned(),
                },
                insert_value: (*cmd).to_string(),
                run_on_enter: *run_on_enter,
            })
            .collect();
    }

    if let Some(at_pos) = text.rfind('@') {
        let preceded_by_boundary = at_pos == 0
            || text
                .get(..at_pos)
                .and_then(|before| before.chars().next_back())
                .is_some_and(char::is_whitespace);
        if preceded_by_boundary
            && let Some(token) = text.get(at_pos + 1..)
            && !token.chars().any(char::is_whitespace)
        {
            let prefix_before_at = text.get(..at_pos).unwrap_or("");
            let mut scored: Vec<(i32, &String)> = workspace_files
                .iter()
                .filter_map(|path| fuzzy_score_path(path, token).map(|score| (score, path)))
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            return scored
                .into_iter()
                .take(8)
                .map(|(_, rel_path)| CompletionCandidate {
                    kind: CompletionKind::File {
                        rel_path: rel_path.clone(),
                    },
                    insert_value: format!("{prefix_before_at}@{rel_path} "),
                    run_on_enter: false,
                })
                .collect();
        }
    }

    Vec::new()
}

fn find_transcript_matches(items: &[TranscriptItem], query: &str) -> Vec<Uuid> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let needle = trimmed.to_lowercase();
    items
        .iter()
        .filter_map(|item| match item {
            TranscriptItem::UserPrompt { id, text, .. }
            | TranscriptItem::AssistantText { id, text, .. } => {
                text.to_lowercase().contains(&needle).then_some(*id)
            }
            TranscriptItem::IrcMessage { id, body, .. } => {
                body.to_lowercase().contains(&needle).then_some(*id)
            }
            TranscriptItem::Thinking { .. }
            | TranscriptItem::ToolCall { .. }
            | TranscriptItem::SystemNotice { .. } => None,
        })
        .collect()
}

fn strip_inline_markdown_preview(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        let without_heading = trimmed.trim_start_matches('#').trim_start();
        let without_bullet = without_heading
            .strip_prefix("- ")
            .or_else(|| without_heading.strip_prefix("* "))
            .unwrap_or(without_heading);
        if !cleaned.is_empty() && !without_bullet.is_empty() {
            cleaned.push(' ');
        }
        cleaned.push_str(without_bullet);
    }
    let stripped = cleaned
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");
    // Strip remaining single `*` emphasis markers when flanking word characters.
    let chars: Vec<char> = stripped.chars().collect();
    let mut out = String::with_capacity(stripped.len());
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '*' {
            let prev_ws = idx == 0 || chars[idx - 1].is_whitespace();
            let next_ws = idx + 1 >= chars.len() || chars[idx + 1].is_whitespace();
            if !(prev_ws && next_ws) {
                continue;
            }
        }
        out.push(ch);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_preview_chars(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_chars == 0 || collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    out.push('…');
    out
}

fn format_recap_clipboard_text(recap: &ThreadRecap) -> String {
    let mut out = String::from("## Thread Recap\n\n");
    if !recap.goal.is_empty() {
        out.push_str(&format!("**Goal:** {}\n", recap.goal));
    }
    out.push_str(&format!(
        "**Activity:** {} turns · {} tool calls",
        recap.turn_count, recap.tool_calls_total
    ));
    if recap.tool_calls_failed > 0 {
        out.push_str(&format!(" ({} failed)", recap.tool_calls_failed));
    }
    out.push('\n');
    if !recap.files_touched.is_empty() {
        out.push_str(&format!(
            "**Files Touched:** {}\n",
            recap.files_touched.join(", ")
        ));
    }
    if !recap.key_takeaways.is_empty() {
        out.push_str("\n**Key Takeaways:**\n");
        for point in &recap.key_takeaways {
            out.push_str(&format!("- {point}\n"));
        }
    }
    out
}

fn is_pi_family_backend(backend: AgentBackend) -> bool {
    backend.is_pi_family()
}

fn format_attachment_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn is_builtin_slash_command(trimmed: &str) -> bool {
    matches!(
        trimmed,
        "/customize"
            | "/surface"
            | "/options"
            | "/settings"
            | "/context"
            | "/usage"
            | "/model"
            | "/provider"
            | "/providers"
            | "/login"
            | "/attach"
            | "/image"
            | "/clear"
            | "/new"
            | "/diff"
            | "/scm"
            | "/commit"
            | "/history"
            | "/recap"
            | "/export"
            | "/stop"
            | "/compact"
    ) || trimmed.starts_with("/browse")
        || trimmed.starts_with("/settings ")
        || trimmed.starts_with("/provider ")
        || trimmed.starts_with("/providers ")
        || trimmed.starts_with("/login ")
}

fn effective_thinking_visibility_for_surface(
    _backend: AgentBackend,
    _cfg: &AgentHarnessSettings,
    surface: &AgentSurfaceConfig,
) -> ThinkingVisibility {
    match surface.thinking_style {
        AgentThinkingStyle::Hidden => ThinkingVisibility::Hidden,
        AgentThinkingStyle::Expanded => ThinkingVisibility::Expanded,
        AgentThinkingStyle::TernNarrative
        | AgentThinkingStyle::CollapsiblePill
        | AgentThinkingStyle::Hairline => ThinkingVisibility::Collapsed,
    }
}

#[cfg(test)]
fn effective_thinking_visibility(
    backend: AgentBackend,
    cfg: &AgentHarnessSettings,
) -> ThinkingVisibility {
    if is_pi_family_backend(backend) {
        if cfg.thinking_visibility == ThinkingVisibility::Hidden || cfg.pi.hide_thinking_block {
            return ThinkingVisibility::Hidden;
        }
        if cfg.pi.model.expand_thinking_blocks {
            return ThinkingVisibility::Expanded;
        }
    }
    cfg.thinking_visibility
}

#[cfg(test)]
fn format_pi_provider_model(provider: Option<&str>, model: Option<&str>) -> String {
    let prov = provider.map(str::trim).filter(|s| !s.is_empty());
    let mdl = model.map(str::trim).filter(|s| !s.is_empty());
    match (prov, mdl) {
        (Some(p), Some(m)) => {
            if m.contains('/') || m.contains(':') {
                m.to_string()
            } else {
                format!("{p} · {m}")
            }
        }
        (None, Some(m)) => m.to_string(),
        (Some(p), None) => format!("{p} · auto"),
        (None, None) => "auto".to_string(),
    }
}

fn pi_thinking_short_label(level: PiThinkingLevel) -> &'static str {
    match level {
        PiThinkingLevel::Off => "Off",
        PiThinkingLevel::Minimal => "Min",
        PiThinkingLevel::Low => "Low",
        PiThinkingLevel::Medium => "Med",
        PiThinkingLevel::High => "High",
        PiThinkingLevel::XHigh => "XHigh",
        PiThinkingLevel::Max => "Max",
    }
}

fn pi_thinking_level_color(level: PiThinkingLevel, bt: &BezelTheme) -> Hsla {
    match level {
        PiThinkingLevel::Off => bt.text_faint,
        PiThinkingLevel::Minimal | PiThinkingLevel::Low => bt.text_muted,
        PiThinkingLevel::Medium => bt.text,
        PiThinkingLevel::High => bt.accent,
        PiThinkingLevel::XHigh => bt.warning,
        PiThinkingLevel::Max => bt.danger,
    }
}

fn pi_compaction_signature(status: &PiCompactionStatus) -> String {
    format!(
        "{}:{:?}:{:?}:{}",
        status.active,
        status.tokens_before,
        status.tokens_after,
        status.summary.as_deref().unwrap_or("")
    )
}

fn format_pi_compaction_summary(status: &PiCompactionStatus) -> String {
    match (status.tokens_before, status.tokens_after) {
        (Some(before), Some(after)) => format!(
            "Context compacted: {} → {} tokens",
            compact_window_num(before),
            compact_window_num(after)
        ),
        (Some(before), None) => {
            format!("Context compacted from {} tokens", compact_window_num(before))
        }
        (None, Some(after)) => {
            format!("Context compacted to {} tokens", compact_window_num(after))
        }
        (None, None) => "Context compacted".to_string(),
    }
}

fn format_pi_retry_label(retry: &PiRetryStatus) -> String {
    let delay = if retry.delay_ms >= 1_000 {
        format!("{:.1}s", retry.delay_ms as f64 / 1000.0)
    } else {
        format!("{}ms", retry.delay_ms)
    };
    let reason = retry.reason.trim();
    if reason.is_empty() {
        format!(
            "Retrying ({}/{}) in {delay}",
            retry.attempt, retry.max_retries
        )
    } else {
        format!(
            "Retrying ({}/{}) in {delay} — {}",
            retry.attempt,
            retry.max_retries,
            truncate_preview_chars(reason, 96)
        )
    }
}

// ── Inline Artifact Parsing, Bounded Async Loading & Card Renderer ──────────

fn is_raster_image_format(format: &str) -> bool {
    matches!(format, "png" | "jpg" | "jpeg" | "webp" | "gif")
}

fn is_text_artifact_format(format: &str) -> bool {
    !is_raster_image_format(format)
}

fn normalize_artifact_format(raw: &str) -> Option<String> {
    let cleaned = raw.trim().trim_matches(|c| c == '.' || c == '"' || c == '\'');
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "image/svg+xml" | "svg+xml" | "svg" => "svg",
        "image/png" | "png" => "png",
        "image/jpeg" | "image/jpg" | "jpeg" => "jpeg",
        "jpg" => "jpg",
        "image/webp" | "webp" => "webp",
        "image/gif" | "gif" => "gif",
        "text/html" | "application/xhtml+xml" | "html" | "htm" => "html",
        "text/markdown" | "markdown" => "markdown",
        "md" => "md",
        "text/x-mermaid" | "mermaid" | "mmd" => "mermaid",
        "application/vnd.vega-lite" | "vega-lite" | "vegalite" | "vl" => "vega-lite",
        "application/vnd.vega" | "vega" => "vega",
        "chart" => "chart",
        "code" | "text/plain" | "txt" | "json" | "js" | "ts" | "tsx" | "jsx" | "py" | "rs" => {
            if lower == "text/plain" || lower == "txt" {
                "code"
            } else {
                return Some(lower);
            }
        }
        other => return Some(other.to_string()),
    };
    Some(mapped.to_string())
}

fn extract_json_string_field(val: &serde_json::Value, keys: &[&str]) -> Option<String> {
    let obj = val.as_object()?;
    for key in keys {
        if let Some(s) = obj.get(*key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_json_content_field(val: &serde_json::Value) -> Option<String> {
    let obj = val.as_object()?;
    const CONTENT_KEYS: &[&str] = &[
        "content", "source", "svg", "code", "html", "markdown", "spec", "data",
    ];
    for key in CONTENT_KEYS {
        if let Some(field) = obj.get(*key) {
            if let Some(s) = field.as_str() {
                if !s.trim().is_empty() {
                    return Some(s.to_string());
                }
            } else if (field.is_object() || field.is_array())
                && let Ok(pretty) = serde_json::to_string_pretty(field)
                && !pretty.trim().is_empty()
            {
                return Some(pretty);
            }
        }
    }
    None
}

fn parse_artifact_output_metadata(
    output: &str,
) -> (Option<String>, Option<String>, Option<String>, Option<PathBuf>) {
    let mut title: Option<String> = None;
    let mut version: Option<String> = None;
    let mut format: Option<String> = None;
    let mut file_path: Option<PathBuf> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();

        // Parse: `Saved artifact "<title>" v1 (svg): /path/to/v1.svg`
        if title.is_none()
            && let Some(pos) = lower.find("artifact \"")
        {
            let after_quote = pos + "artifact \"".len();
            if let Some(rest) = line.get(after_quote..)
                && let Some(end_quote) = rest.find('"')
            {
                if let Some(t) = rest.get(..end_quote).map(str::trim)
                    && !t.is_empty()
                {
                    title = Some(t.to_string());
                }
                if let Some(tail) = rest.get(end_quote + 1..) {
                    for token in tail.split_whitespace() {
                        let clean_tok = token.trim_matches(|c: char| {
                            matches!(c, '(' | ')' | ':' | ',' | ';' | '.')
                        });
                        if version.is_none()
                            && clean_tok.len() >= 2
                            && (clean_tok.starts_with('v') || clean_tok.starts_with('V'))
                            && clean_tok[1..].chars().all(|c| c.is_ascii_digit())
                        {
                            version = Some(format!("v{}", &clean_tok[1..]));
                        }
                        if format.is_none()
                            && token.starts_with('(')
                            && let Some(close_idx) = token.find(')')
                            && let Some(inner) = token.get(1..close_idx)
                        {
                            format = normalize_artifact_format(inner);
                        }
                    }
                }
            }
        }

        // Parse path after `: ` on any line (preferring absolute or home-relative paths)
        if file_path.is_none() {
            let mut search_from = 0usize;
            while let Some(rel_idx) = line.get(search_from..).and_then(|s| s.find(": ")) {
                let abs_idx = search_from + rel_idx + 2;
                if let Some(candidate_raw) = line.get(abs_idx..) {
                    let candidate = candidate_raw
                        .trim()
                        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '<' | '>'));
                    let looks_like_path = candidate.starts_with('/')
                        || candidate.starts_with("~/")
                        || candidate.starts_with("./")
                        || candidate.starts_with("../")
                        || (candidate.len() >= 3
                            && candidate.as_bytes()[0].is_ascii_alphabetic()
                            && candidate.as_bytes()[1] == b':'
                            && (candidate.as_bytes()[2] == b'\\' || candidate.as_bytes()[2] == b'/'));
                    if looks_like_path && !candidate.is_empty() {
                        file_path = Some(PathBuf::from(candidate));
                        break;
                    }
                }
                search_from = abs_idx;
            }
        }
    }

    (title, version, format, file_path)
}

fn parse_artifact_tool_call(
    name: &str,
    summary: &str,
    input: &str,
    output: Option<&str>,
) -> Option<ParsedArtifact> {
    let lower_name = name.trim().to_ascii_lowercase();
    if lower_name != "artifact" && !lower_name.contains("artifact") {
        return None;
    }

    let input_json = serde_json::from_str::<serde_json::Value>(input).ok();
    let (out_title, out_version, out_format, out_path) = output
        .map(parse_artifact_output_metadata)
        .unwrap_or((None, None, None, None));

    let title = input_json
        .as_ref()
        .and_then(|v| extract_json_string_field(v, &["title", "name", "id", "slug"]))
        .or(out_title)
        .or_else(|| {
            let trimmed = summary.trim();
            (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(name.trim()))
                .then(|| trimmed.to_string())
        })
        .unwrap_or_else(|| "Artifact".to_string());

    let version = out_version.or_else(|| {
        input_json.as_ref().and_then(|v| {
            let obj = v.as_object()?;
            let ver = obj.get("version")?;
            if let Some(s) = ver.as_str() {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else if t.starts_with('v') || t.starts_with('V') {
                    Some(format!("v{}", &t[1..]))
                } else {
                    Some(format!("v{t}"))
                }
            } else {
                ver.as_u64().map(|n| format!("v{n}"))
            }
        })
    });

    let file_path = out_path.or_else(|| {
        input_json
            .as_ref()
            .and_then(|v| extract_json_string_field(v, &["file_path", "path"]))
            .map(PathBuf::from)
    });

    let inline_content = input_json.as_ref().and_then(extract_json_content_field);

    let format = input_json
        .as_ref()
        .and_then(|v| extract_json_string_field(v, &["format", "type", "kind", "mime_type"]))
        .and_then(|raw| normalize_artifact_format(&raw))
        .or(out_format)
        .or_else(|| {
            file_path
                .as_ref()
                .and_then(|p| p.extension())
                .and_then(|ext| ext.to_str())
                .and_then(normalize_artifact_format)
        })
        .or_else(|| {
            inline_content.as_deref().and_then(|c| {
                let lower = c.to_ascii_lowercase();
                if lower.contains("<svg") {
                    Some("svg".to_string())
                } else if lower.contains("<!doctype html") || lower.contains("<html") {
                    Some("html".to_string())
                } else {
                    None
                }
            })
        })
        .unwrap_or_else(|| "code".to_string());

    Some(ParsedArtifact {
        title,
        version,
        format,
        file_path,
        inline_content,
    })
}

fn resolve_artifact_path_against_cwd(cwd: &Path, raw: &Path) -> PathBuf {
    if let Some(raw_str) = raw.to_str()
        && let Some(stripped) = raw_str.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(stripped);
    }
    if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        cwd.join(raw)
    }
}

fn read_artifact_file_bounded(path: &Path) -> ArtifactLoadState {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open(path) else {
        return ArtifactLoadState::Failed(format!("Could not read {}", path.display()));
    };
    let mut buf = Vec::new();
    let limit = MAX_ARTIFACT_PREVIEW_BYTES.saturating_add(1);
    match file.take(limit).read_to_end(&mut buf) {
        Ok(_) => {
            if (buf.len() as u64) > MAX_ARTIFACT_PREVIEW_BYTES {
                ArtifactLoadState::Failed("Artifact exceeds 8 MB inline preview limit.".to_string())
            } else {
                ArtifactLoadState::Loaded(buf)
            }
        }
        Err(err) => ArtifactLoadState::Failed(format!("Failed reading artifact: {err}")),
    }
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#')?;
    match hex.len() {
        3 | 4 => {
            let r = u8::from_str_radix(hex.get(0..1)?, 16).ok()? * 17;
            let g = u8::from_str_radix(hex.get(1..2)?, 16).ok()? * 17;
            let b = u8::from_str_radix(hex.get(2..3)?, 16).ok()? * 17;
            Some((r, g, b))
        }
        6 | 8 => {
            let r = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
            let g = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
            let b = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn parse_hex_color_luminance(raw: &str) -> Option<f32> {
    let (r, g, b) = parse_hex_rgb(raw)?;
    Some((0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) / 255.0)
}

fn parse_rgb_fn(raw: &str) -> Option<(u8, u8, u8)> {
    let lower = raw.trim().to_ascii_lowercase();
    let inner = lower.strip_prefix("rgb(")?.strip_suffix(')')?;
    let mut parts = inner.split(',').map(|p| p.trim().parse::<u8>().ok());
    let r = parts.next()??;
    let g = parts.next()??;
    let b = parts.next()??;
    if parts.next().is_some() {
        return None;
    }
    Some((r, g, b))
}

fn is_light_canvas_color(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "white" | "#fff" | "#ffffff" | "#f8fafc" | "#f9fafb" | "#fafafa" | "#fefefe" | "#fdfdfd"
    ) {
        return true;
    }
    if let Some((r, g, b)) = parse_hex_rgb(&lower).or_else(|| parse_rgb_fn(&lower)) {
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let lum = (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) / 255.0;
        return max_c.saturating_sub(min_c) <= 20 && lum > 0.92;
    }
    false
}

fn is_dark_canvas_color(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "black" {
        return true;
    }
    if let Some((r, g, b)) = parse_hex_rgb(&lower).or_else(|| parse_rgb_fn(&lower)) {
        let lum = (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) / 255.0;
        return lum < 0.30;
    }
    false
}

fn rect_looks_like_canvas_bg(tag_lower: &str, rect_index: usize) -> bool {
    tag_lower.contains("width=\"100%\"")
        || tag_lower.contains("width='100%'")
        || ((tag_lower.contains("x=\"0\"")
            || tag_lower.contains("x='0'")
            || !tag_lower.contains(" x="))
            && (tag_lower.contains("y=\"0\"")
                || tag_lower.contains("y='0'")
                || !tag_lower.contains(" y="))
            && (tag_lower.contains("height=\"100%\"")
                || tag_lower.contains("height='100%'")
                || rect_index == 1))
}

fn extract_style_prop<'a>(style: &'a str, prop: &str) -> Option<&'a str> {
    for decl in style.split(';') {
        if let Some((k, v)) = decl.split_once(':')
            && k.trim().eq_ignore_ascii_case(prop)
        {
            return Some(v.trim());
        }
    }
    None
}

fn svg_has_dark_canvas_background(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    if lower.contains("background:#1")
        || lower.contains("background: #1")
        || lower.contains("background:#0")
        || lower.contains("background: #0")
        || lower.contains("background:#2")
        || lower.contains("background: #2")
        || lower.contains("background-color:#1")
        || lower.contains("background-color: #1")
        || lower.contains("background-color:#0")
        || lower.contains("background-color: #0")
        || lower.contains("background-color:#2")
        || lower.contains("background-color: #2")
    {
        return true;
    }

    let mut scan = 0usize;
    let mut rects_checked = 0usize;
    while rects_checked < 3
        && let Some(rel) = lower.get(scan..).and_then(|s| s.find("<rect"))
    {
        let start = scan + rel;
        let Some(end_rel) = lower.get(start..).and_then(|s| s.find('>')) else {
            break;
        };
        let end = start + end_rel + 1;
        let Some(tag) = lower.get(start..end) else {
            break;
        };
        rects_checked += 1;
        scan = end;

        if !rect_looks_like_canvas_bg(tag, rects_checked) {
            continue;
        }
        let fill_val = extract_attr_value(tag, "fill").or_else(|| {
            extract_attr_value(tag, "style").and_then(|st| extract_style_prop(st, "fill"))
        });
        if let Some(fill) = fill_val
            && is_dark_canvas_color(fill)
        {
            return true;
        }
    }
    false
}

fn remap_dark_canvas_color(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "black" | "#000" | "#000000" | "#111" | "#111111" | "#111827" | "#0f172a" | "#1e293b"
        | "#1f2937" | "#222" | "#222222" | "#333" | "#333333" | "#374151" | "#334155"
        | "#262626" | "#171717" | "#18181b" | "#27272a" => return Some("#e4e7ee"),
        "dimgray" | "dimgrey" | "gray" | "grey" | "slategray" | "slategrey" | "#4b5563"
        | "#475569" | "#555" | "#555555" | "#666" | "#666666" | "#64748b" | "#6b7280"
        | "#777" | "#777777" | "#52525b" | "#71717a" | "#525252" | "#737373" => {
            return Some("#9ca3af");
        }
        "lightgray" | "lightgrey" | "silver" | "gainsboro" | "#e5e7eb" | "#e2e8f0" | "#d1d5db"
        | "#cbd5e1" | "#ddd" | "#dddddd" | "#eee" | "#eeeeee" | "#f3f4f6" | "#f1f5f9"
        | "#cccccc" | "#ccc" | "#e4e4e7" | "#d4d4d8" => return Some("#2c303a"),
        _ => {}
    }

    if let Some((r, g, b)) = parse_hex_rgb(&lower).or_else(|| parse_rgb_fn(&lower)) {
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        // Preserve all chromatic data colors (blues, teals, oranges, greens, purples, reds) untouched.
        if max_c.saturating_sub(min_c) <= 24 {
            let lum = (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) / 255.0;
            if lum < 0.25 {
                return Some("#e4e7ee");
            } else if lum < 0.50 {
                return Some("#9ca3af");
            } else if (0.76..0.97).contains(&lum) {
                return Some("#2c303a");
            }
        }
    }
    None
}

fn replace_attr_value_in_tag(tag: &str, attr: &str, new_val: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = lower.find(&needle) {
            let val_start = pos + needle.len();
            if let Some(rest) = tag.get(val_start..)
                && let Some(rel_end) = rest.find(quote)
            {
                let val_end = val_start + rel_end;
                let mut out = String::with_capacity(tag.len() + new_val.len());
                if let Some(prefix) = tag.get(..val_start) {
                    out.push_str(prefix);
                }
                out.push_str(new_val);
                if let Some(suffix) = tag.get(val_end..) {
                    out.push_str(suffix);
                }
                return out;
            }
        }
    }
    tag.to_string()
}

fn rewrite_css_declarations_for_dark_canvas(css: &str, strip_light_bg: bool) -> String {
    let mut out = String::with_capacity(css.len() + 16);
    for (idx, part) in css.split(';').enumerate() {
        if idx > 0 {
            out.push(';');
        }
        let Some((raw_prop, raw_val)) = part.split_once(':') else {
            out.push_str(part);
            continue;
        };
        let prop_trimmed = raw_prop.trim();
        let val_trimmed = raw_val.trim();
        let (val_core, important_suffix) = if let Some(stripped) = val_trimmed
            .strip_suffix("!important")
            .or_else(|| val_trimmed.strip_suffix("!IMPORTANT"))
        {
            (stripped.trim(), " !important")
        } else {
            (val_trimmed, "")
        };

        let replacement = if strip_light_bg
            && (prop_trimmed.eq_ignore_ascii_case("background")
                || prop_trimmed.eq_ignore_ascii_case("background-color")
                || prop_trimmed.eq_ignore_ascii_case("fill"))
            && is_light_canvas_color(val_core)
        {
            Some("transparent")
        } else if prop_trimmed.eq_ignore_ascii_case("fill")
            || prop_trimmed.eq_ignore_ascii_case("stroke")
            || prop_trimmed.eq_ignore_ascii_case("color")
            || prop_trimmed.eq_ignore_ascii_case("stop-color")
        {
            remap_dark_canvas_color(val_core)
        } else {
            None
        };

        if let Some(rep) = replacement {
            out.push_str(raw_prop);
            out.push_str(": ");
            out.push_str(rep);
            out.push_str(important_suffix);
        } else {
            out.push_str(part);
        }
    }
    out
}

fn rewrite_svg_tag_for_dark_canvas(
    tag: &str,
    is_canvas_bg_rect: bool,
    svg_has_root_fill: bool,
) -> String {
    let mut current = tag.to_string();
    let tag_lower = current.to_ascii_lowercase();
    let is_svg_root = tag_lower.starts_with("<svg");
    let is_text_el = tag_lower.starts_with("<text")
        && tag_lower
            .as_bytes()
            .get(5)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>');

    if is_canvas_bg_rect {
        if let Some(fill) = extract_attr_value(&current, "fill")
            && is_light_canvas_color(fill)
        {
            current = replace_attr_value_in_tag(&current, "fill", "transparent");
        }
        if let Some(style) = extract_attr_value(&current, "style") {
            let rewritten = rewrite_css_declarations_for_dark_canvas(style, true);
            current = replace_attr_value_in_tag(&current, "style", &rewritten);
        }
        return current;
    }

    for attr in ["fill", "stroke", "color", "stop-color"] {
        if let Some(val) = extract_attr_value(&current, attr)
            && let Some(remapped) = remap_dark_canvas_color(val)
        {
            current = replace_attr_value_in_tag(&current, attr, remapped);
        }
    }

    if let Some(style) = extract_attr_value(&current, "style") {
        let rewritten = rewrite_css_declarations_for_dark_canvas(style, is_svg_root);
        current = replace_attr_value_in_tag(&current, "style", &rewritten);
    }

    if is_text_el && !svg_has_root_fill {
        let has_fill_attr = extract_attr_value(&current, "fill").is_some();
        let has_fill_style = extract_attr_value(&current, "style")
            .and_then(|st| extract_style_prop(st, "fill"))
            .is_some();
        if !has_fill_attr && !has_fill_style {
            if let Some(prefix) = current.strip_suffix("/>") {
                current = format!("{prefix} fill=\"#e4e7ee\"/>");
            } else if let Some(prefix) = current.strip_suffix('>') {
                current = format!("{prefix} fill=\"#e4e7ee\">");
            }
        }
    }

    current
}

/// Adapts light-themed SVGs to render natively on a dark canvas with zero white background box:
/// - Converts light/white root canvas `<rect>` fills to `transparent`
/// - Remaps dark charcoal/black text & axis inks to crisp off-white (`#e4e7ee`)
/// - Remaps medium-dark labels to soft muted (`#9ca3af`) and light grey gridlines to `#2c303a`
/// - Preserves chromatic data colors (blues, teals, oranges, greens, purples, reds) untouched
/// - Leaves already dark-themed SVGs untouched.
fn adapt_svg_for_dark_canvas(svg: &str) -> String {
    if svg_has_dark_canvas_background(svg) {
        return svg.to_string();
    }

    let mut out = String::with_capacity(svg.len() + 64);
    let mut scan = 0usize;
    let mut rects_seen = 0usize;
    let mut in_style_block = false;
    let mut svg_has_root_fill = false;

    while let Some(rel_lt) = svg.get(scan..).and_then(|s| s.find('<')) {
        let tag_start = scan + rel_lt;
        if let Some(between) = svg.get(scan..tag_start) {
            if in_style_block {
                // Rewrite CSS rules inside `<style>...</style>` cleanly per `{ ... }` block
                let mut css_scan = 0usize;
                while let Some(open_rel) = between.get(css_scan..).and_then(|s| s.find('{')) {
                    let open_idx = css_scan + open_rel;
                    if let Some(before) = between.get(css_scan..=open_idx) {
                        out.push_str(before);
                    }
                    let body_start = open_idx + 1;
                    if let Some(close_rel) = between.get(body_start..).and_then(|s| s.find('}')) {
                        let close_idx = body_start + close_rel;
                        if let Some(decls) = between.get(body_start..close_idx) {
                            let rewritten = rewrite_css_declarations_for_dark_canvas(decls, true);
                            out.push_str(&rewritten);
                        }
                        out.push('}');
                        css_scan = close_idx + 1;
                    } else {
                        if let Some(rest) = between.get(body_start..) {
                            out.push_str(rest);
                        }
                        css_scan = between.len();
                        break;
                    }
                }
                if let Some(tail) = between.get(css_scan..) {
                    out.push_str(tail);
                }
            } else {
                out.push_str(between);
            }
        }

        let Some(rel_gt) = svg.get(tag_start..).and_then(|s| s.find('>')) else {
            if let Some(rest) = svg.get(tag_start..) {
                out.push_str(rest);
            }
            return out;
        };
        let tag_end = tag_start + rel_gt + 1;
        let Some(tag) = svg.get(tag_start..tag_end) else {
            break;
        };
        let tag_lower = tag.to_ascii_lowercase();

        if tag_lower.starts_with("<style") {
            in_style_block = !tag_lower.ends_with("/>");
            out.push_str(tag);
        } else if tag_lower.starts_with("</style") {
            in_style_block = false;
            out.push_str(tag);
        } else if tag_lower.starts_with("</")
            || tag_lower.starts_with("<!--")
            || tag_lower.starts_with("<?")
            || tag_lower.starts_with("<!")
        {
            out.push_str(tag);
        } else {
            if tag_lower.starts_with("<svg") && extract_attr_value(tag, "fill").is_some() {
                svg_has_root_fill = true;
            }
            let is_canvas_bg_rect = if tag_lower.starts_with("<rect")
                && tag_lower
                    .as_bytes()
                    .get(5)
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
            {
                rects_seen += 1;
                rects_seen <= 3 && rect_looks_like_canvas_bg(&tag_lower, rects_seen)
            } else {
                false
            };
            let rewritten = rewrite_svg_tag_for_dark_canvas(tag, is_canvas_bg_rect, svg_has_root_fill);
            out.push_str(&rewritten);
        }

        scan = tag_end;
    }

    if let Some(tail) = svg.get(scan..) {
        out.push_str(tail);
    }
    out
}

fn extract_attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = lower.find(&needle) {
            let start = pos + needle.len();
            if let Some(rest) = tag.get(start..)
                && let Some(end) = rest.find(quote)
            {
                return rest.get(..end).map(str::trim);
            }
        }
    }
    None
}

#[cfg_attr(not(test), allow(dead_code))]
fn svg_has_explicit_canvas_background_rect(lower: &str) -> bool {
    let mut scan = 0usize;
    let mut rects_checked = 0usize;
    while rects_checked < 3
        && let Some(rel) = lower.get(scan..).and_then(|s| s.find("<rect"))
    {
        let start = scan + rel;
        let Some(end_rel) = lower.get(start..).and_then(|s| s.find('>')) else {
            break;
        };
        let end = start + end_rel + 1;
        let Some(tag) = lower.get(start..end) else {
            break;
        };
        rects_checked += 1;
        scan = end;

        let looks_like_bg = tag.contains("width=\"100%\"")
            || tag.contains("width='100%'")
            || ((tag.contains("x=\"0\"") || tag.contains("x='0'") || !tag.contains(" x="))
                && (tag.contains("y=\"0\"") || tag.contains("y='0'") || !tag.contains(" y="))
                && (tag.contains("height=\"100%\"")
                    || tag.contains("height='100%'")
                    || tag.contains("rx=\"")
                    || rects_checked == 1));
        if !looks_like_bg {
            continue;
        }
        if let Some(fill) = extract_attr_value(tag, "fill") {
            let fill_l = fill.trim();
            if !fill_l.is_empty() && fill_l != "none" && fill_l != "transparent" {
                if fill_l == "black"
                    || fill_l.starts_with("url(")
                    || parse_hex_color_luminance(fill_l).is_some_and(|lum| lum < 0.30)
                {
                    return true;
                }
                if fill_l == "white"
                    || parse_hex_color_luminance(fill_l).is_some_and(|lum| lum > 0.75)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` when an SVG lacks its own canvas background `<rect>` and uses dark ink strokes
/// or fills that would disappear against a dark charcoal card background.
#[cfg_attr(not(test), allow(dead_code))]
fn svg_needs_light_canvas(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    if svg_has_explicit_canvas_background_rect(&lower) {
        return false;
    }
    if lower.contains("background:#1")
        || lower.contains("background: #1")
        || lower.contains("background:#0")
        || lower.contains("background: #0")
        || lower.contains("background-color:#1")
        || lower.contains("background-color: #1")
        || lower.contains("background-color:#0")
        || lower.contains("background-color: #0")
    {
        return false;
    }

    const DARK_INK_TOKENS: &[&str] = &[
        "stroke=\"black\"",
        "stroke='black'",
        "fill=\"black\"",
        "fill='black'",
        "stroke:black",
        "stroke: black",
        "fill:black",
        "fill: black",
        "\"#000\"",
        "'#000'",
        "\"#000000\"",
        "'#000000'",
        "\"#111\"",
        "'#111'",
        "\"#111111\"",
        "'#111111'",
        "\"#222\"",
        "'#222'",
        "\"#222222\"",
        "'#222222'",
        "\"#333\"",
        "'#333'",
        "\"#333333\"",
        "'#333333'",
        "\"#0f172a\"",
        "\"#1e293b\"",
        "\"#1f2937\"",
        "\"#374151\"",
        "rgb(0,",
        "rgb(17,",
        "rgb(34,",
        "rgb(51,",
    ];
    DARK_INK_TOKENS.iter().any(|tok| lower.contains(tok))
}

fn extract_inline_svg_from_html(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<svg")?;
    let end_tag = lower.get(start..)?.find("</svg>")?;
    let end = start + end_tag + "</svg>".len();
    html.get(start..end).map(|s| s.to_string())
}

#[allow(clippy::too_many_arguments)]
fn render_inline_artifact_card(
    item_id: Uuid,
    artifact: &ParsedArtifact,
    status: ToolCallStatus,
    duration_ms: Option<u64>,
    surface: &AgentSurfaceConfig,
    palette: &AgentSurfacePalette,
    pane_key: u64,
    copied_item_key: Option<u64>,
    artifact_cache: &HashMap<PathBuf, ArtifactLoadState>,
    artifact_source_view: &HashSet<Uuid>,
    cwd: &Path,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let item_key = item_id.as_u64_pair().0;
    let scoped_key = pane_key.wrapping_mul(31) ^ item_key;
    let is_dark = bt.appearance.is_dark();
    let hover_bg = bt.element_hover;
    let is_copied = copied_item_key == Some(item_key);
    let show_source = artifact_source_view.contains(&item_id);
    let fmt = artifact.format.as_str();
    let can_toggle_source = is_text_artifact_format(fmt);
    let painter = Painter::of(cx);

    let resolved_path = artifact
        .file_path
        .as_ref()
        .map(|p| resolve_artifact_path_against_cwd(cwd, p));
    let cache_state = resolved_path
        .as_ref()
        .and_then(|p| artifact_cache.get(p));

    let resolved_text: Option<String> = artifact.inline_content.clone().or_else(|| {
        match cache_state {
            Some(ArtifactLoadState::Loaded(bytes)) => {
                Some(String::from_utf8_lossy(bytes).into_owned())
            }
            _ => None,
        }
    });

    let title_lower = artifact.title.to_ascii_lowercase();
    let category_icon = if matches!(fmt, "chart" | "vega-lite" | "vega")
        || title_lower.contains("chart")
        || title_lower.contains("plot")
        || title_lower.contains("graph")
    {
        glyph::ChartColumn
    } else if matches!(fmt, "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif") {
        glyph::Image
    } else {
        glyph::Sparkles
    };
    let icon_color: Hsla = if is_dark {
        gpui::rgb(0x2dd4bf).into()
    } else {
        bt.accent
    };
    let positive_tone: Hsla = if surface.color_blind_mode {
        gpui::rgb(0x38bdf8).into()
    } else {
        bt.success
    };

    let meta_badge = match artifact.version.as_deref() {
        Some(ver) => format!("{ver} · {fmt}"),
        None => fmt.to_string(),
    };
    let dur_label = duration_ms.map(format_duration_ms);
    let copy_payload = resolved_text.clone().or_else(|| {
        resolved_path
            .as_ref()
            .map(|p| p.display().to_string())
    });

    let artifact_group = SharedString::from(format!("agent-artifact-grp-{pane_key}-{item_key}"));
    let header_bar = div()
        .w_full()
        .px(px(2.0))
        .pb(px(6.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .flex_1()
                .child(if matches!(status, ToolCallStatus::Running) {
                    render_activity_indicator(
                        format!("artifact-spin-{pane_key}-{item_key}"),
                        surface.motion,
                        &painter,
                        bt,
                        cx,
                    )
                } else {
                    bicons::icon(category_icon)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(icon_color)
                        .into_any_element()
                })
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .truncate()
                        .child(artifact.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child(meta_badge),
                )
                .when_some(dur_label, |el, dur| {
                    el.child(
                        div()
                            .flex_none()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(dur),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(3.0))
                .opacity(if is_copied || show_source { 1.0 } else { 0.45 })
                .group_hover(artifact_group.clone(), |s| s.opacity(1.0))
                .when(can_toggle_source && resolved_text.is_some(), |el| {
                    el.child(
                        div()
                            .id(("artifact-src-toggle", scoped_key))
                            .h(px(22.0))
                            .px(px(6.5))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    if show_source {
                                        "Show rendered preview"
                                    } else {
                                        "Inspect artifact source"
                                    },
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_artifact_source_view(item_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(if show_source {
                                    glyph::Eye
                                } else {
                                    glyph::Code
                                })
                                .size(px(11.0))
                                .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child(if show_source { "Preview" } else { "Source" }),
                            ),
                    )
                })
                .when_some(resolved_path.clone(), |el, open_path| {
                    let tip_path = open_path.display().to_string();
                    el.child(
                        div()
                            .id(("artifact-open-btn", scoped_key))
                            .h(px(22.0))
                            .px(px(6.5))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| {
                                Tooltip::text(format!("Open {tip_path}"), window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_artifact_externally(open_path.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::ExternalLink)
                                    .size(px(11.0))
                                    .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child("Open"),
                            ),
                    )
                })
                .when_some(copy_payload, |el, payload| {
                    el.child(
                        div()
                            .id(("artifact-copy-btn", scoped_key))
                            .h(px(22.0))
                            .px(px(6.5))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    if is_copied {
                                        "Copied"
                                    } else {
                                        "Copy artifact source"
                                    },
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_transcript_text(item_key, payload.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(if is_copied {
                                    glyph::Check
                                } else {
                                    glyph::Copy
                                })
                                .size(px(11.0))
                                .text_color(if is_copied {
                                    positive_tone
                                } else {
                                    bt.text_faint
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if is_copied {
                                        positive_tone
                                    } else {
                                        bt.text_muted
                                    })
                                    .child(if is_copied { "Copied" } else { "Copy" }),
                            ),
                    )
                }),
        );

    let md_opts = MarkdownRenderOptions {
        prose_font_scale: surface.prose_font_scale,
        code_font_scale: surface.code_font_scale,
        large_headings: surface.large_headings,
        colorful_markdown: surface.colorful_markdown,
        render_mermaid: true,
        render_svg_figures: true,
        render_embedded_images: true,
    };
    let md_seed = pane_key.wrapping_mul(53) ^ item_key;

    let (is_frameless_canvas, frame_body): (bool, AnyElement) = if matches!(status, ToolCallStatus::Running)
        || (resolved_text.is_none()
            && !is_raster_image_format(fmt)
            && matches!(cache_state, Some(ArtifactLoadState::Loading) | None)
            && resolved_path.is_some())
    {
        (
            false,
            div()
                .w_full()
                .px(px(14.0))
                .py(px(16.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(render_activity_indicator(
                    format!("artifact-loading-{pane_key}-{item_key}"),
                    surface.motion,
                    &painter,
                    bt,
                    cx,
                ))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text_muted)
                        .child("Rendering artifact…"),
                )
                .into_any_element(),
        )
    } else if show_source
        && let Some(ref text) = resolved_text
    {
        let lang = match fmt {
            "md" => "markdown",
            "vega-lite" | "vega" | "chart" => "json",
            other => other,
        };
        (
            false,
            div()
                .id(("artifact-src-scroll", scoped_key))
                .w_full()
                .max_h(px(320.0))
                .overflow_y_scroll()
                .p(px(10.0))
                .child(
                    CodeBlock::new(("artifact-code-copy", scoped_key), text.clone())
                        .language(lang)
                        .copyable(false)
                        .font_scale(surface.code_font_scale)
                        .monochrome(!surface.colorful_markdown),
                )
                .into_any_element(),
        )
    } else if is_raster_image_format(fmt)
        && let Some(ref img_path) = resolved_path
    {
        (
            true,
            div()
                .w_full()
                .py(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(img_path.clone())
                        .w_full()
                        .max_h(px(400.0))
                        .rounded(px(10.0))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
        )
    } else if let Some(ref text) = resolved_text {
        match fmt {
            "svg" => {
                let adapted = if is_dark {
                    adapt_svg_for_dark_canvas(text)
                } else {
                    text.clone()
                };
                let normalized = normalize_svg_for_gpui(&adapted);
                let image = Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    normalized.into_bytes(),
                ));
                (
                    true,
                    div()
                        .w_full()
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(image)
                                .w_full()
                                .max_h(px(380.0))
                                .rounded(px(8.0))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element(),
                )
            }
            "mermaid" => {
                let fenced = format!("```mermaid\n{text}\n```");
                (
                    true,
                    div()
                        .w_full()
                        .py(px(4.0))
                        .child(MarkdownView::new(md_seed, fenced).with_options(md_opts))
                        .into_any_element(),
                )
            }
            "vega-lite" | "vega" => {
                let fenced = format!("```vega-lite\n{text}\n```");
                (
                    true,
                    div()
                        .w_full()
                        .py(px(4.0))
                        .child(MarkdownView::new(md_seed, fenced).with_options(md_opts))
                        .into_any_element(),
                )
            }
            "chart" => {
                let fenced = format!("```chart\n{text}\n```");
                (
                    true,
                    div()
                        .w_full()
                        .py(px(4.0))
                        .child(MarkdownView::new(md_seed, fenced).with_options(md_opts))
                        .into_any_element(),
                )
            }
            "markdown" | "md" => (
                true,
                div()
                    .w_full()
                    .py(px(4.0))
                    .child(MarkdownView::new(md_seed, text.clone()).with_options(md_opts))
                    .into_any_element(),
            ),
            "html" => {
                let inline_svg = extract_inline_svg_from_html(text);
                let open_html_path = resolved_path.clone();
                if let Some(svg_snippet) = inline_svg {
                    let adapted = if is_dark {
                        adapt_svg_for_dark_canvas(&svg_snippet)
                    } else {
                        svg_snippet
                    };
                    let normalized = normalize_svg_for_gpui(&adapted);
                    let image = Arc::new(Image::from_bytes(
                        ImageFormat::Svg,
                        normalized.into_bytes(),
                    ));
                    let mut col = div().w_full().flex().flex_col().child(
                        div()
                            .w_full()
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(image)
                                    .w_full()
                                    .max_h(px(380.0))
                                    .rounded(px(8.0))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    );
                    if let Some(path) = open_html_path {
                        col = col.child(
                            div()
                                .w_full()
                                .py(px(4.0))
                                .flex()
                                .items_center()
                                .justify_end()
                                .child(
                                    div()
                                        .id(("artifact-html-browser-foot", scoped_key))
                                        .h(px(22.0))
                                        .px(px(8.0))
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.5))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_artifact_externally(path.clone(), cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            bicons::icon(glyph::ExternalLink)
                                                .size(px(11.0))
                                                .text_color(bt.text_faint),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(bt.text_muted)
                                                .child("Open in Browser"),
                                        ),
                                ),
                        );
                    }
                    (true, col.into_any_element())
                } else {
                    let col = div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(
                                    bicons::icon(glyph::Globe)
                                        .size(px(14.0))
                                        .flex_none()
                                        .text_color(icon_color),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(bt.text_muted)
                                        .truncate()
                                        .child("Interactive HTML artifact"),
                                ),
                        )
                        .when_some(open_html_path, |el, path| {
                            el.child(
                                div()
                                    .id(("artifact-html-browser", scoped_key))
                                    .h(px(24.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .bg(palette.composer_bg)
                                    .border_1()
                                    .border_color(palette.border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_artifact_externally(path.clone(), cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::ExternalLink)
                                            .size(px(11.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text)
                                            .child("Open in Browser"),
                                    ),
                            )
                        });
                    (false, col.into_any_element())
                }
            }
            _ => (
                false,
                div()
                    .id(("artifact-fallback-scroll", scoped_key))
                    .w_full()
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .p(px(10.0))
                    .child(
                        CodeBlock::new(("artifact-fallback-copy", scoped_key), text.clone())
                            .language(fmt)
                            .copyable(false)
                            .font_scale(surface.code_font_scale)
                            .monochrome(!surface.colorful_markdown),
                    )
                    .into_any_element(),
            ),
        }
    } else if let Some(ArtifactLoadState::Failed(err)) = cache_state {
        (
            false,
            div()
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child(err.clone())
                .into_any_element(),
        )
    } else {
        (
            false,
            div()
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child("Artifact saved — click Open to view.")
                .into_any_element(),
        )
    };

    div()
        .id(("agent-inline-artifact", scoped_key))
        .group(artifact_group)
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(header_bar)
        .child(if is_frameless_canvas {
            div()
                .w_full()
                .flex_none()
                .child(frame_body)
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex_none()
                .rounded(px(10.0))
                .bg(palette.card_bg)
                .border_1()
                .border_color(if matches!(status, ToolCallStatus::Failed) {
                    bt.danger.opacity(0.45)
                } else {
                    palette.border_subtle
                })
                .overflow_hidden()
                .child(frame_body)
                .into_any_element()
        })
        .into_any_element()
}

const DEFAULT_TRANSCRIPT_WINDOW_ENTRIES: usize = 32;
const TRANSCRIPT_WINDOW_STEP: usize = 32;

struct TranscriptWindow {
    auto_follow: bool,
    start: usize,
    active_rail_prompt_id: Option<Uuid>,
    pending_scroll_item_id: Option<Uuid>,
}

impl TranscriptWindow {
    fn latest() -> Self {
        Self {
            auto_follow: true,
            start: usize::MAX,
            active_rail_prompt_id: None,
            pending_scroll_item_id: None,
        }
    }

    fn follow_latest(&mut self) {
        *self = Self::latest();
    }

    fn start_for(&mut self, entries: &[TranscriptRenderEntry], items: &[TranscriptItem]) -> usize {
        // Pin the beginning while reading history so new output can't push it out.
        let mut start = entries.len().saturating_sub(DEFAULT_TRANSCRIPT_WINDOW_ENTRIES);
        if !self.auto_follow {
            start = start.min(self.start);
        }
        if let Some(target) = self.pending_scroll_item_id
            && let Some(idx) = entries.iter().position(|entry| {
                matches!(entry, TranscriptRenderEntry::Single(i) if items[*i].id() == target)
            })
        {
            start = start.min(idx.saturating_sub(4));
        }
        self.start = compute_transcript_window_start(entries, items, entries.len() - start);
        self.start
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptRailAnchor {
    turn_number: usize,
    item_id: Uuid,
    preview: String,
}

fn truncate_single_line_preview(text: &str, max_chars: usize) -> String {
    // Stop at the preview boundary, even for a pasted file or a long tool prompt.
    let chars = text.split_whitespace().enumerate().flat_map(|(i, word)| {
        (i > 0).then_some(' ').into_iter().chain(word.chars())
    });
    let mut out = String::new();
    for (count, ch) in chars.enumerate() {
        if count >= max_chars {
            out.push('…');
            return out;
        }
        out.push(ch);
    }
    out
}

fn collect_prompt_rail_anchors(
    entries: &[TranscriptRenderEntry],
    items: &[TranscriptItem],
) -> Vec<PromptRailAnchor> {
    let mut anchors = Vec::new();
    for entry in entries {
        if let TranscriptRenderEntry::Single(item_idx) = entry
            && let Some(TranscriptItem::UserPrompt { id, text, .. }) = items.get(*item_idx)
        {
            let turn_number = anchors.len() + 1;
            let preview = {
                let p = truncate_single_line_preview(text, 64);
                if p.is_empty() {
                    format!("Message #{turn_number}")
                } else {
                    p
                }
            };
            anchors.push(PromptRailAnchor {
                turn_number,
                item_id: *id,
                preview,
            });
        }
    }
    anchors
}

/// Computes the starting entry index for the visible transcript window so long-running
/// agents only mount and layout the latest `max_visible` entries during streaming, snapping
/// slightly back (up to 6 entries) to a `UserPrompt` boundary when nearby.
fn compute_transcript_window_start(
    entries: &[TranscriptRenderEntry],
    items: &[TranscriptItem],
    max_visible: usize,
) -> usize {
    if entries.len() <= max_visible {
        return 0;
    }
    let raw_start = entries.len().saturating_sub(max_visible);
    let snap_floor = raw_start.saturating_sub(6);
    for idx in (snap_floor..=raw_start).rev() {
        if let TranscriptRenderEntry::Single(item_idx) = entries[idx]
            && matches!(items.get(item_idx), Some(TranscriptItem::UserPrompt { .. }))
        {
            return idx;
        }
    }
    raw_start
}

#[allow(clippy::too_many_arguments)]
fn render_transcript_prompt_rail(
    anchors: &[PromptRailAnchor],
    active_prompt_id: Option<Uuid>,
    top_offset: f32,
    bottom_offset: f32,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<AgentView>,
) -> AnyElement {
    let is_dark = bt.appearance.is_dark();
    let accent_col: Hsla = if is_dark {
        gpui::rgb(0x8b7cf6).into()
    } else {
        bt.accent
    };
    let tick_idle = bt.text_faint.opacity(if is_dark { 0.42 } else { 0.36 });
    let tick_hover = accent_col.opacity(0.90);
    let last_anchor_id = anchors.last().map(|a| a.item_id);
    let highlighted_id = active_prompt_id.or(last_anchor_id);

    // Compact row spacing when there are many turns so all horizontal ticks stay visible.
    let tick_row_h = if anchors.len() > 36 {
        7.0
    } else if anchors.len() > 20 {
        9.0
    } else {
        12.0
    };

    let ticks = anchors.iter().map(|anchor| {
        let item_id = anchor.item_id;
        let is_active = highlighted_id == Some(item_id);
        let tip = format!("#{} · {}", anchor.turn_number, anchor.preview);
        let tick_w = if is_active { 18.0 } else { 11.0 };
        let tick_h = if is_active { 3.0 } else { 2.0 };
        let tick_bg = if is_active { accent_col } else { tick_idle };
        let key = pane_key
            .wrapping_mul(31)
            .wrapping_add(anchor.turn_number as u64);

        div()
            .id(("agent-prompt-rail-tick", key))
            .w(px(24.0))
            .h(px(tick_row_h))
            .flex()
            .items_center()
            .justify_end()
            .pr(px(3.0))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.transcript_window.active_rail_prompt_id = Some(item_id);
                this.scroll_to_item_id(item_id, cx);
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(tick_w))
                    .h(px(tick_h))
                    .rounded_full()
                    .bg(tick_bg)
                    .hover(move |s| s.w(px(18.0)).h(px(3.0)).bg(tick_hover)),
            )
    });

    div()
        .id(("agent-prompt-rail", pane_key))
        .absolute()
        .top(px(top_offset))
        .bottom(px(bottom_offset))
        .right(px(5.0))
        .w(px(26.0))
        .flex()
        .flex_col()
        .items_end()
        .justify_center()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(ticks)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_limit_counts_unique_overflow_and_preserves_preparation_errors() {
        let image = |n| AgentImageAttachment {
            path: format!("{n}.png").into(),
            mime_type: "image/png".into(),
            file_name: format!("{n}.png"),
            byte_len: 1,
        };
        let mut pending = Vec::new();
        assert!(merge_image_attachments(&mut pending, (0..7).map(image), &[]).is_none());
        let notice = merge_image_attachments(
            &mut pending,
            [6, 7, 8, 8, 9].map(image),
            &["broken.png".into(), "empty.png".into()],
        );
        assert_eq!(pending.len(), 8);
        assert_eq!(pending[7].file_name, "7.png");
        let (tone, message) = notice.unwrap();
        assert!(matches!(tone, NoticeTone::Danger));
        assert!(message.contains("Skipped 2 images"));
        assert!(message.contains("Failed to attach 2 images"));
        assert!(message.contains("broken.png"));
        let (tone, message) = merge_image_attachments(&mut pending, [image(8)], &[]).unwrap();
        assert!(matches!(tone, NoticeTone::Warning));
        assert!(message.contains("Skipped 1 image."));
    }

    #[test]
    fn skill_completion_accepts_short_and_canonical_names_without_sending() {
        let skills = [("code-review".into(), "Review changes".into())];
        for input in ["/", "/CODE", "/skill:", "/skill:code-review"] {
            let mut hits = compute_completion_candidates(input, &[]);
            add_skill_completions(input, &skills, &mut hits);
            assert!(hits.iter().take(3).any(|hit| {
                hit.insert_value == "/skill:code-review " && !hit.run_on_enter
            }));
        }
        for input in ["/skill:code-review ", "/code please", "/missing"] {
            let mut hits = Vec::new();
            add_skill_completions(input, &skills, &mut hits);
            assert!(hits.is_empty());
        }
    }

    #[test]
    fn build_requires_an_idle_editable_session_but_ask_remains_available() {
        let mut cfg = AgentHarnessSettings::default();
        let commands = |cfg: &AgentHarnessSettings, mode, running| {
            let mut hits = Vec::new();
            add_runtime_commands("/", cfg, mode, running, &mut hits);
            hits.into_iter().map(|hit| hit.insert_value).collect::<Vec<_>>()
        };
        assert_eq!(commands(&cfg, AgentMode::Auto, false), ["/ask ", "/build ", "/goal "]);
        assert_eq!(commands(&cfg, AgentMode::Plan, false), ["/ask ", "/goal "]);
        assert_eq!(commands(&cfg, AgentMode::Auto, true), ["/ask ", "/goal "]);
        cfg.emu_extensions_disabled.push("emu-btw".to_string());
        cfg.pi.tasks.goal_mode = false;
        assert!(commands(&cfg, AgentMode::Auto, false).is_empty());
    }

    #[test]
    fn slash_completions_only_advertise_working_commands() {
        let all = compute_completion_candidates("/", &[]);
        let names: Vec<&str> = all
            .iter()
            .filter_map(|c| match &c.kind {
                CompletionKind::Slash { command, .. } => Some(command.as_str()),
                CompletionKind::File { .. } => None,
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "/customize",
                "/settings",
                "/context",
                "/usage",
                "/model",
                "/provider",
                "/login",
                "/attach",
                "/diff",
                "/scm",
                "/commit",
                "/compact",
                "/recap",
                "/export",
                "/clear",
                "/new",
                "/history",
                "/stop"
            ]
        );

        let customize_hit = compute_completion_candidates("/cust", &[]);
        assert_eq!(customize_hit.len(), 1);
        assert_eq!(customize_hit[0].insert_value, "/customize");
        assert!(customize_hit[0].run_on_enter);

        let settings_hit = compute_completion_candidates("/set", &[]);
        assert_eq!(settings_hit.len(), 1);
        assert_eq!(settings_hit[0].insert_value, "/settings");
        assert!(settings_hit[0].run_on_enter);

        let context_hit = compute_completion_candidates("/cont", &[]);
        assert_eq!(context_hit.len(), 1);
        assert_eq!(context_hit[0].insert_value, "/context");
        assert!(context_hit[0].run_on_enter);

        let usage_hit = compute_completion_candidates("/us", &[]);
        assert_eq!(usage_hit.len(), 1);
        assert_eq!(usage_hit[0].insert_value, "/usage");
        assert!(usage_hit[0].run_on_enter);

        let model_hit = compute_completion_candidates("/mod", &[]);
        assert_eq!(model_hit.len(), 1);
        assert_eq!(model_hit[0].insert_value, "/model");
        assert!(model_hit[0].run_on_enter);

        let login_hit = compute_completion_candidates("/log", &[]);
        assert_eq!(login_hit.len(), 1);
        assert_eq!(login_hit[0].insert_value, "/login ");
        assert!(!login_hit[0].run_on_enter);
        assert!(is_builtin_slash_command("/login"));
        assert!(is_builtin_slash_command("/login openai-codex"));

        let filtered = compute_completion_candidates("/hi", &[]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].insert_value, "/history");
        assert!(filtered[0].run_on_enter);

        let recap_hit = compute_completion_candidates("/rec", &[]);
        assert_eq!(recap_hit.len(), 1);
        assert_eq!(recap_hit[0].insert_value, "/recap");
        assert!(recap_hit[0].run_on_enter);

        let export_hit = compute_completion_candidates("/exp", &[]);
        assert_eq!(export_hit.len(), 1);
        assert_eq!(export_hit[0].insert_value, "/export");
        assert!(export_hit[0].run_on_enter);
    }

    #[test]
    fn at_file_completions_use_cached_paths_and_ignore_emails() {
        let files = vec![
            "Cargo.toml".to_string(),
            "crates/term_core/src/agent.rs".to_string(),
            "crates/term_app/src/agent_view.rs".to_string(),
        ];

        assert!(compute_completion_candidates("mail foo@bar", &files).is_empty());

        let hits = compute_completion_candidates("fix café @agent_view", &files);
        assert!(!hits.is_empty());
        assert_eq!(
            hits[0].insert_value,
            "fix café @crates/term_app/src/agent_view.rs "
        );
        assert!(!hits[0].run_on_enter);
    }

    #[test]
    fn transcript_find_matches_prompts_and_assistant_only_skipping_tools_and_thinking() {
        let user_id = Uuid::new_v4();
        let thinking_id = Uuid::new_v4();
        let tool_id = Uuid::new_v4();
        let assistant_id = Uuid::new_v4();
        let notice_id = Uuid::new_v4();

        let items = vec![
            TranscriptItem::UserPrompt {
                id: user_id,
                text: "Check Synara search behavior".to_string(),
                timestamp_ms: 1,
                attachments: Vec::new(),
            },
            TranscriptItem::Thinking {
                id: thinking_id,
                text: "Synara thinking noise should be skipped".to_string(),
                collapsed: true,
                started_ms: 2,
                duration_ms: Some(10),
            },
            TranscriptItem::ToolCall {
                id: tool_id,
                call_id: None,
                name: "bash".to_string(),
                summary: "synara tool blob".to_string(),
                input: "synara".to_string(),
                output: Some("synara raw output".to_string()),
                status: ToolCallStatus::Succeeded,
                collapsed: true,
                started_ms: 3,
                duration_ms: Some(20),
            },
            TranscriptItem::AssistantText {
                id: assistant_id,
                text: "Done! Implemented SYNARA search cleanly.".to_string(),
            },
            TranscriptItem::SystemNotice {
                id: notice_id,
                text: "synara system notice".to_string(),
                is_error: false,
                is_info: false,
            },
        ];

        assert!(find_transcript_matches(&items, "   ").is_empty());
        assert_eq!(
            find_transcript_matches(&items, "synara"),
            vec![user_id, assistant_id]
        );
    }

    #[test]
    fn truncate_preview_chars_is_utf8_safe() {
        let text = "hello   🚀✨ café world";
        let short = truncate_preview_chars(text, 10);
        assert!(short.ends_with('…'));
        assert!(short.chars().count() <= 10);
    }

    #[test]
    fn strip_inline_markdown_preview_removes_bold_italic_and_code_markers() {
        let raw = "## **Analyzing task usage** I need to inspect `CONTEXT.md` and *details*.\n- Next step";
        assert_eq!(
            strip_inline_markdown_preview(raw),
            "Analyzing task usage I need to inspect CONTEXT.md and details. Next step"
        );
        let raw2 = "**Analyzing task usage** I need to grasp __expected__ `task` usage.";
        assert_eq!(
            strip_inline_markdown_preview(raw2),
            "Analyzing task usage I need to grasp expected task usage."
        );
    }

    #[test]
    fn tern_acp_fold_groups_consecutive_completed_tools_and_preserves_active_failed_expanded() {
        let t1 = Uuid::new_v4();
        let t2 = Uuid::new_v4();
        let t3 = Uuid::new_v4();
        let failed_id = Uuid::new_v4();
        let running_id = Uuid::new_v4();
        let expanded_id = Uuid::new_v4();

        let snap = AgentTranscriptState {
            items: vec![
                TranscriptItem::ToolCall {
                    id: t1,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "src/lib.rs".to_string(),
                    input: "{}".to_string(),
                    output: Some("ok".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 1,
                    duration_ms: Some(120),
                },
                TranscriptItem::ToolCall {
                    id: t2,
                    call_id: None,
                    name: "edit".to_string(),
                    summary: "src/lib.rs".to_string(),
                    input: "{}".to_string(),
                    output: Some("ok".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 2,
                    duration_ms: Some(250),
                },
                TranscriptItem::ToolCall {
                    id: t3,
                    call_id: None,
                    name: "bash".to_string(),
                    summary: "cargo test".to_string(),
                    input: "{}".to_string(),
                    output: Some("ok".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 3,
                    duration_ms: Some(800),
                },
                TranscriptItem::ToolCall {
                    id: failed_id,
                    call_id: None,
                    name: "bash".to_string(),
                    summary: "cargo check".to_string(),
                    input: "{}".to_string(),
                    output: Some("err".to_string()),
                    status: ToolCallStatus::Failed,
                    collapsed: true,
                    started_ms: 4,
                    duration_ms: Some(100),
                },
                TranscriptItem::ToolCall {
                    id: expanded_id,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "Cargo.toml".to_string(),
                    input: "{}".to_string(),
                    output: Some("ok".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: false,
                    started_ms: 5,
                    duration_ms: Some(40),
                },
                TranscriptItem::ToolCall {
                    id: running_id,
                    call_id: None,
                    name: "bash".to_string(),
                    summary: "cargo build".to_string(),
                    input: "{}".to_string(),
                    output: None,
                    status: ToolCallStatus::Running,
                    collapsed: true,
                    started_ms: 6,
                    duration_ms: None,
                },
            ],
            ..AgentTranscriptState::default()
        };

        let entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
        );
        assert_eq!(entries.len(), 4);
        match &entries[0] {
            TranscriptRenderEntry::FoldedToolRun {
                group_key,
                indices,
                category_counts,
                total_duration_ms,
                expanded,
            } => {
                assert_eq!(*group_key, t1);
                assert_eq!(indices, &vec![0, 1, 2]);
                assert_eq!(*total_duration_ms, 1170);
                assert!(!*expanded);
                assert_eq!(
                    format_folded_tool_summary(indices.len(), category_counts),
                    "3 tool calls · 1 read · 1 edit · 1 bash"
                );
            }
            other => panic!("expected FoldedToolRun, got {other:?}"),
        }
        assert_eq!(entries[1], TranscriptRenderEntry::Single(3));
        assert_eq!(entries[2], TranscriptRenderEntry::Single(4));
        assert_eq!(entries[3], TranscriptRenderEntry::Single(5));

        let expanded = group_transcript_entries(
            &snap,
            true,
            true,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
        );
        assert_eq!(expanded.len(), 4);
        assert!(matches!(
            &expanded[0],
            TranscriptRenderEntry::FoldedToolRun { expanded: true, indices, .. }
                if indices == &vec![0, 1, 2]
        ));
    }

    #[test]
    fn context_window_formatting_and_color_buckets() {
        assert_eq!(
            format_context_meter_label(42_100, 200_000),
            "42.1k / 200k · 21%"
        );
        assert_eq!(
            format_context_meter_label(185_000, 200_000),
            "185.0k / 200k · 93%"
        );
        assert_eq!(classify_context_meter_tone(0.21), ContextMeterTone::Healthy);
        assert_eq!(classify_context_meter_tone(0.70), ContextMeterTone::Healthy);
        assert_eq!(classify_context_meter_tone(0.71), ContextMeterTone::Warning);
        assert_eq!(classify_context_meter_tone(0.90), ContextMeterTone::Warning);
        assert_eq!(
            classify_context_meter_tone(0.91),
            ContextMeterTone::Critical
        );
    }

    #[test]
    fn provider_handoff_summary_formats_goal_files_and_takeaways() {
        let items = vec![
            TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Refactor the ACP tool cards in crates/term_app/src/agent_view.rs".to_string(),
                timestamp_ms: 1,
                attachments: Vec::new(),
            },
            TranscriptItem::ToolCall {
                id: Uuid::new_v4(),
                call_id: None,
                name: "edit".to_string(),
                summary: "crates/term_app/src/agent_view.rs".to_string(),
                input: r#"{"file_path":"crates/term_app/src/agent_view.rs"}"#.to_string(),
                output: Some("updated".to_string()),
                status: ToolCallStatus::Succeeded,
                collapsed: true,
                started_ms: 2,
                duration_ms: Some(150),
            },
            TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: "- Added typed tool cards and inline diff previews.\n- Wired Shift+Tab mode cycling.".to_string(),
            },
        ];

        let handoff = format_provider_handoff_context(
            AgentBackend::Omp,
            AgentBackend::Emu,
            &items,
        );
        assert!(handoff.contains("[Handoff Context from OMP -> Emu]"));
        assert!(handoff.contains("Goal: Refactor the ACP tool cards"));
        assert!(handoff.contains("crates/term_app/src/agent_view.rs"));
        assert!(handoff.contains("Continue from this context:"));
    }

    #[test]
    fn extract_at_file_mentions_deduplicates_and_ignores_emails() {
        let mentions = extract_at_file_mentions(
            "Check @crates/term_app/src/agent_view.rs, @Cargo.toml and @Cargo.toml (not foo@bar.com)",
        );
        assert_eq!(
            mentions,
            vec![
                "crates/term_app/src/agent_view.rs".to_string(),
                "Cargo.toml".to_string()
            ]
        );
    }

    #[test]
    fn thinking_visibility_modes_collapsed_expanded_and_hidden() {
        let mut snap = AgentTranscriptState::default();
        term_core::apply_stream_event(
            &mut snap,
            term_core::AgentStreamEvent::ThinkingDelta("Analyzing plan".to_string()),
        );
        term_core::apply_stream_event(
            &mut snap,
            term_core::AgentStreamEvent::TextDelta("Final answer".to_string()),
        );

        let initial_collapsed = match &snap.items[0] {
            TranscriptItem::Thinking { collapsed, .. } => *collapsed,
            other => panic!("expected Thinking item, got {other:?}"),
        };
        assert!(
            initial_collapsed,
            "Thinking items must initialize with collapsed = true"
        );

        let collapsed_entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
        );
        assert_eq!(collapsed_entries.len(), 2);
        assert!(is_thinking_effective_collapsed(
            initial_collapsed,
            ThinkingVisibility::Collapsed
        ));
        assert!(!is_thinking_effective_collapsed(
            !initial_collapsed,
            ThinkingVisibility::Collapsed
        ));

        let expanded_entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Expanded,
        );
        assert_eq!(expanded_entries.len(), 2);
        assert!(!is_thinking_effective_collapsed(
            initial_collapsed,
            ThinkingVisibility::Expanded
        ));
        assert!(is_thinking_effective_collapsed(
            !initial_collapsed,
            ThinkingVisibility::Expanded
        ));

        let hidden_entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Hidden,
        );
        assert_eq!(hidden_entries, vec![TranscriptRenderEntry::Single(1)]);
    }

    #[test]
    fn context_hud_prioritizes_project_and_instructions_ahead_of_global_and_slash_has_compact() {
        let entries = vec![
            DiscoveredAgentConfig {
                label: "OMP Global Config".to_string(),
                path: PathBuf::from("/home/u/.omp/agent/config.yml"),
                kind: AgentConfigKind::OmpConfig,
                scope: AgentConfigScope::Global,
                exists: true,
                summary: "ok".to_string(),
            },
            DiscoveredAgentConfig {
                label: "Claude Global Settings".to_string(),
                path: PathBuf::from("/home/u/.claude/settings.json"),
                kind: AgentConfigKind::ClaudeSettings,
                scope: AgentConfigScope::Global,
                exists: true,
                summary: "ok".to_string(),
            },
            DiscoveredAgentConfig {
                label: "OMP Project Config".to_string(),
                path: PathBuf::from("/repo/.omp/config.yml"),
                kind: AgentConfigKind::OmpConfig,
                scope: AgentConfigScope::Project,
                exists: true,
                summary: "ok".to_string(),
            },
            DiscoveredAgentConfig {
                label: "CLAUDE.md".to_string(),
                path: PathBuf::from("/repo/CLAUDE.md"),
                kind: AgentConfigKind::Instructions,
                scope: AgentConfigScope::Project,
                exists: true,
                summary: "ok".to_string(),
            },
            DiscoveredAgentConfig {
                label: "AGENTS.md".to_string(),
                path: PathBuf::from("/repo/AGENTS.md"),
                kind: AgentConfigKind::Instructions,
                scope: AgentConfigScope::Project,
                exists: true,
                summary: "ok".to_string(),
            },
            DiscoveredAgentConfig {
                label: "Claude Project Settings".to_string(),
                path: PathBuf::from("/repo/.claude/settings.json"),
                kind: AgentConfigKind::ClaudeSettings,
                scope: AgentConfigScope::Project,
                exists: true,
                summary: "ok".to_string(),
            },
        ];

        let chips = select_context_hud_configs(&entries);
        let labels: Vec<&str> = chips.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            labels,
            vec!["CLAUDE.md", "AGENTS.md", ".omp/config.yml", ".claude/settings"]
        );

        let slash = compute_completion_candidates("/comp", &[]);
        assert!(
            slash.iter().any(|c| c.insert_value == "/compact"),
            "/compact must be registered in SLASH_COMMANDS"
        );
    }

    #[test]
    fn agent_responsive_breakpoints_are_strictly_ordered() {
        const {
            assert!(AGENT_COMPACT_COMPOSER_WIDTH_PX < AGENT_COMPACT_HEADER_WIDTH_PX);
            assert!(AGENT_COMPACT_HEADER_WIDTH_PX < AGENT_DRAWER_OVERLAY_WIDTH_PX);
        }
    }

    #[test]
    fn pi_provider_model_and_thinking_helpers_format_cleanly() {
        assert_eq!(
            format_pi_provider_model(Some("anthropic"), Some("claude-sonnet-4-6")),
            "anthropic · claude-sonnet-4-6"
        );
        assert_eq!(
            format_pi_provider_model(Some("anthropic"), None),
            "anthropic · auto"
        );
        assert_eq!(
            format_pi_provider_model(Some("openai"), Some("openai/gpt-5")),
            "openai/gpt-5"
        );
        assert_eq!(format_pi_provider_model(None, None), "auto");

        let short_labels: Vec<&str> = PiThinkingLevel::ALL
            .iter()
            .copied()
            .map(pi_thinking_short_label)
            .collect();
        assert_eq!(
            short_labels,
            vec!["Off", "Min", "Low", "Med", "High", "XHigh", "Max"]
        );
    }

    #[test]
    fn pi_hide_thinking_block_overrides_expanded_to_hidden_for_pi_family() {
        let mut cfg = AgentHarnessSettings {
            thinking_visibility: ThinkingVisibility::Expanded,
            ..AgentHarnessSettings::default()
        };
        cfg.pi.hide_thinking_block = true;

        assert_eq!(
            effective_thinking_visibility(AgentBackend::Emu, &cfg),
            ThinkingVisibility::Hidden
        );

        cfg.pi.hide_thinking_block = false;
        cfg.pi.model.expand_thinking_blocks = true;
        cfg.thinking_visibility = ThinkingVisibility::Collapsed;
        assert_eq!(
            effective_thinking_visibility(AgentBackend::Emu, &cfg),
            ThinkingVisibility::Expanded
        );

        cfg.thinking_visibility = ThinkingVisibility::Hidden;
        assert_eq!(
            effective_thinking_visibility(AgentBackend::Emu, &cfg),
            ThinkingVisibility::Hidden
        );
    }

    #[test]
    fn pi_compaction_and_retry_strip_labels_are_clear() {
        let comp = PiCompactionStatus {
            active: false,
            summary: Some("Trimmed old tool logs".to_string()),
            tokens_before: Some(142_000),
            tokens_after: Some(24_000),
        };
        assert_eq!(
            format_pi_compaction_summary(&comp),
            "Context compacted: 142k → 24k tokens"
        );

        let retry = PiRetryStatus {
            attempt: 2,
            max_retries: 3,
            delay_ms: 2_000,
            reason: "rate limit".to_string(),
        };
        assert_eq!(
            format_pi_retry_label(&retry),
            "Retrying (2/3) in 2.0s — rate limit"
        );

        assert!(is_builtin_slash_command("/settings"));
        assert!(is_builtin_slash_command("/settings providers"));
        assert!(is_builtin_slash_command("/context"));
        assert!(is_builtin_slash_command("/usage"));
        assert!(is_builtin_slash_command("/model"));
        assert!(is_builtin_slash_command("/provider"));
        assert!(is_builtin_slash_command("/providers"));
        assert!(is_builtin_slash_command("/provider openai"));
        assert!(is_builtin_slash_command("/compact"));
        assert!(is_builtin_slash_command("/stop"));
        assert!(is_builtin_slash_command("/attach"));
        assert!(is_builtin_slash_command("/image"));
        assert!(
            SLASH_COMMANDS.iter().any(|(cmd, _, _)| *cmd == "/attach"),
            "/attach must be registered in SLASH_COMMANDS"
        );
        assert!(!is_builtin_slash_command("steer the agent now"));

        assert_eq!(
            effort_for_pi_thinking(PiThinkingLevel::XHigh),
            AgentEffort::XHigh
        );
        assert_eq!(
            effort_for_pi_thinking(PiThinkingLevel::Max),
            AgentEffort::XHigh
        );
        assert_eq!(
            effort_for_pi_thinking(PiThinkingLevel::High),
            AgentEffort::High
        );
        assert_eq!(
            effort_for_pi_thinking(PiThinkingLevel::Medium),
            AgentEffort::Medium
        );
        assert_eq!(
            effort_for_pi_thinking(PiThinkingLevel::Low),
            AgentEffort::Low
        );
    }

    #[test]
    fn grouping_prefers_metadata_category_but_item_duration() {
        let tool = |name: &str, duration_ms| TranscriptItem::ToolCall {
            id: Uuid::new_v4(),
            call_id: None,
            name: name.to_string(),
            summary: String::new(),
            input: String::new(),
            output: None,
            status: ToolCallStatus::Succeeded,
            collapsed: true,
            started_ms: 1,
            duration_ms,
        };
        let mut snap = AgentTranscriptState {
            items: vec![tool("custom", None), tool("view_file", Some(5)), tool("read", Some(7))],
            ..AgentTranscriptState::default()
        };
        let first = snap.tool_metadata.entry(snap.items[0].id()).or_default();
        first.category = ToolCategory::Read;
        first.duration_ms = Some(11);
        let last = snap.tool_metadata.entry(snap.items[2].id()).or_default();
        last.category = ToolCategory::Search;
        last.duration_ms = Some(99);

        assert!(is_groupable_file_read_item(&snap, &snap.items[0]));
        assert!(is_groupable_file_read_item(&snap, &snap.items[1]));
        assert!(!is_groupable_file_read_item(&snap, &snap.items[2]));
        assert_eq!(
            tally_tool_categories(&snap, &[0, 1, 2]),
            (vec![(ToolCategory::Read, 2), (ToolCategory::Search, 1)], 23)
        );
    }

    #[test]
    fn consecutive_file_reads_group_into_chip_runs_and_shell_helpers_work() {
        let r1 = Uuid::new_v4();
        let r2 = Uuid::new_v4();
        let r3 = Uuid::new_v4();
        let mut snap = AgentTranscriptState {
            items: vec![
                TranscriptItem::ToolCall {
                    id: r1,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "crates/term_app/src/agent_view.rs".to_string(),
                    input: r#"{"file_path":"crates/term_app/src/agent_view.rs"}"#.to_string(),
                    output: Some("line1\nline2".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 1,
                    duration_ms: Some(15),
                },
                TranscriptItem::ToolCall {
                    id: r2,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "crates/term_app/src/components.rs".to_string(),
                    input: r#"{"file_path":"crates/term_app/src/components.rs"}"#.to_string(),
                    output: Some("line1".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 2,
                    duration_ms: Some(25),
                },
                TranscriptItem::ToolCall {
                    id: r3,
                    call_id: None,
                    name: "bash".to_string(),
                    summary: "cargo test".to_string(),
                    input: r#"{"command":"cargo test","description":"Run workspace tests"}"#
                        .to_string(),
                    output: Some("ok".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 3,
                    duration_ms: Some(400),
                },
            ],
            ..AgentTranscriptState::default()
        };

        let entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
        );
        snap.status = AgentRunStatus::Running;
        snap.run_started_ms = Some(1);
        for group_reads in [true, false] {
            let live = group_transcript_entries_with_surface(
                &snap, true, false, &HashSet::new(), ThinkingVisibility::Collapsed,
                group_reads, AgentToolDisplayMode::TernInline,
            );
            assert_eq!(live, (0..3).map(TranscriptRenderEntry::Single).collect::<Vec<_>>());
        }
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            TranscriptRenderEntry::GroupedFileReads {
                group_key: r1,
                indices: vec![0, 1],
                total_duration_ms: 40,
                expanded: false,
            }
        );
        assert_eq!(entries[1], TranscriptRenderEntry::Single(2));

        assert_eq!(
            split_display_file_path("crates/term_app/src/agent_view.rs", Some(1)),
            (Some("src/".to_string()), "agent_view.rs".to_string(), None)
        );
        assert_eq!(detect_shell_lang_badge("bash", "python3 script.py"), "py");
        assert_eq!(detect_shell_lang_badge("bash", "node index.js"), "js");
        assert_eq!(detect_shell_lang_badge("bash", "cargo test"), "sh");
        assert_eq!(
            extract_shell_description(
                "cargo test",
                r#"{"command":"cargo test","description":"Run workspace tests"}"#,
                "cargo test"
            ),
            Some("Run workspace tests".to_string())
        );

        let (head, hidden) = truncate_lines_with_remaining("a\nb\nc\nd\ne\nf", 4);
        assert_eq!(head, "a\nb\nc\nd");
        assert_eq!(hidden, 2);

        let mut cfg = AgentHarnessSettings::default();
        cfg.pi.hide_thinking_block = false;
        cfg.pi.model.expand_thinking_blocks = true;
        assert_eq!(
            effective_thinking_visibility(AgentBackend::Emu, &cfg),
            ThinkingVisibility::Expanded
        );
        assert_eq!(compact_window_num_upper(200_000), "200K");
        assert_eq!(compact_window_num_upper(1_000_000), "1M");
    }

    #[test]
    fn ctrl_c_exit_matcher_accepts_only_plain_ctrl_c() {
        let ctrl_c = gpui::Keystroke::parse("ctrl-c").expect("parse ctrl-c");
        let cmd_c = gpui::Keystroke::parse("cmd-c").expect("parse cmd-c");
        let ctrl_shift_c = gpui::Keystroke::parse("ctrl-shift-c").expect("parse ctrl-shift-c");
        let plain_c = gpui::Keystroke::parse("c").expect("parse c");

        assert!(is_ctrl_c_exit_keystroke(&ctrl_c));
        assert!(!is_ctrl_c_exit_keystroke(&cmd_c));
        assert!(!is_ctrl_c_exit_keystroke(&ctrl_shift_c));
        assert!(!is_ctrl_c_exit_keystroke(&plain_c));
    }

    #[test]
    fn picker_selection_clamps_before_wrapping_when_filtered_list_shrinks() {
        assert_eq!(step_picker_selection(10, 3, false), 1);
        assert_eq!(step_picker_selection(10, 3, true), 0);
        assert_eq!(step_picker_selection(0, 3, false), 2);
        assert_eq!(step_picker_selection(0, 3, true), 1);
        assert_eq!(step_picker_selection(5, 1, false), 0);
        assert_eq!(step_picker_selection(5, 1, true), 0);
        assert_eq!(step_picker_selection(5, 0, false), 0);
    }

    #[test]
    fn pi_thinking_settings_changed_detects_explicit_default_override() {
        let prev = PiSettings::default();
        let same = prev.clone();
        assert_eq!(prev.default_thinking_level, PiThinkingLevel::Medium);
        // Selecting Medium while omp reports High must count as an explicit thinking override.
        assert!(pi_thinking_settings_changed(
            &prev,
            &same,
            PiThinkingLevel::High
        ));
        // No-op when effective thinking is already Medium.
        assert!(!pi_thinking_settings_changed(
            &prev,
            &same,
            PiThinkingLevel::Medium
        ));
        // Changing an unrelated setting must not clobber discovered High thinking.
        let mut unrelated = prev.clone();
        unrelated.retry.enabled = !prev.retry.enabled;
        assert!(!pi_thinking_settings_changed(
            &prev,
            &unrelated,
            PiThinkingLevel::High
        ));
        // Explicitly changing to Low or High always triggers.
        let mut high = prev.clone();
        high.default_thinking_level = PiThinkingLevel::High;
        assert!(pi_thinking_settings_changed(
            &prev,
            &high,
            PiThinkingLevel::High
        ));
    }

    #[test]
    fn customize_and_surface_slash_commands_are_builtin() {
        assert!(is_builtin_slash_command("/customize"));
        assert!(is_builtin_slash_command("/surface"));
        let hits = compute_completion_candidates("/customize", &[]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].insert_value, "/customize");
        assert!(hits[0].run_on_enter);
    }

    #[test]
    fn detailed_floating_status_uses_the_inline_meter_when_available() {
        let mut surface = AgentSurfaceConfig {
            dark_surface_theme: "dracula".into(),
            status_line_preset: AgentStatusLinePreset::Detailed,
            composer_shape: AgentComposerShape::FloatingPill,
            ..Default::default()
        };
        assert!(uses_inline_meter(&surface, true, true));
        assert!(!uses_inline_meter(&surface, false, true));
        assert!(!uses_inline_meter(&surface, true, false));
        surface.composer_shape = AgentComposerShape::StatusBand;
        assert!(!uses_inline_meter(&surface, true, true));
        surface.composer_shape = AgentComposerShape::FloatingPill;
        surface.status_line_preset = AgentStatusLinePreset::Powerline;
        assert!(!uses_inline_meter(&surface, true, true));
    }

    #[test]
    fn resolve_agent_surface_palette_matches_dark_and_light_slugs_cohesively() {
        let dark_bt = BezelTheme::dark();
        let light_bt = BezelTheme::light();

        let default_surface = AgentSurfaceConfig::default();
        let tit = resolve_agent_surface_palette(&default_surface, &dark_bt);
        assert_eq!(tit.root_bg, tit.header_bg);
        assert_eq!(tit.root_bg, dark_bt.bg);
        assert_eq!(tit.card_bg, dark_bt.surface);
        assert_eq!(tit.terminal_well_bg, dark_bt.terminal_bg);
        assert_eq!(tit.composer_bg, dark_bt.surface_raised);
        assert_eq!(tit.user_bubble_bg, dark_bt.surface_raised);
        assert_eq!(tit.border_subtle, dark_bt.border_faint);
        assert_ne!(tit.root_bg, tit.user_bubble_bg);
        assert_ne!(tit.root_bg, tit.composer_bg);

        let charcoal = AgentSurfaceConfig {
            dark_surface_theme: "charcoal".into(),
            ..AgentSurfaceConfig::default()
        };
        let warm = resolve_agent_surface_palette(&charcoal, &dark_bt);
        assert_eq!(warm.root_bg, Hsla::from(gpui::rgb(0x171614)));
        assert_ne!(warm.root_bg, warm.composer_bg);
        assert_eq!(resolve_agent_surface_palette(&charcoal, &light_bt).root_bg, light_bt.bg);

        let nord_surface = AgentSurfaceConfig {
            dark_surface_theme: "nord".to_string(),
            light_surface_theme: "solarized-light".to_string(),
            ..AgentSurfaceConfig::default()
        };
        let nord = resolve_agent_surface_palette(&nord_surface, &dark_bt);
        assert_eq!(nord.root_bg, nord.header_bg);
        assert_ne!(nord.root_bg, tit.root_bg);

        let solar = resolve_agent_surface_palette(&nord_surface, &light_bt);
        assert_eq!(solar.root_bg, solar.header_bg);
        assert_eq!(solar.border_subtle, light_bt.border_faint);
        assert_ne!(solar.root_bg, nord.root_bg);
    }

    #[test]
    fn editorial_thinking_inline_code_and_file_path_helpers_parse_safely() {
        let segs = parse_inline_code_segments(
            "Checking where `normalize_member_id_key` imports `in_ocr` and `fold_ocr`.",
        );
        assert_eq!(
            segs,
            vec![
                (false, "Checking where "),
                (true, "normalize_member_id_key"),
                (false, " imports "),
                (true, "in_ocr"),
                (false, " and "),
                (true, "fold_ocr"),
                (false, "."),
            ]
        );
        // Unclosed backtick falls back safely without panicking
        let unclosed = parse_inline_code_segments("Check `unterminated span");
        assert_eq!(unclosed, vec![(false, "Check `unterminated span")]);

        let (dir, file, rng) = split_display_file_path(
            "~/checkouts/air-1310-bench/scripts/eval_insurance_extraction.py:120-320",
            None,
        );
        assert_eq!(dir.as_deref(), Some("~/checkouts/air-1310-bench/scripts/"));
        assert_eq!(file, "eval_insurance_extraction.py");
        assert_eq!(rng.as_deref(), Some(":120-320"));

        let (dir2, file2, rng2) =
            split_display_file_path("TheGuide/roles/senior-software-engineer.md", Some(2));
        assert_eq!(dir2.as_deref(), Some("TheGuide/roles/"));
        assert_eq!(file2, "senior-software-engineer.md");
        assert_eq!(rng2, None);

        let (dir3, file3, rng3) = split_display_file_path("skill://ste80-humanizer", None);
        assert_eq!(dir3.as_deref(), Some("skill://"));
        assert_eq!(file3, "ste80-humanizer");
        assert_eq!(rng3, None);

        assert_eq!(
            extract_read_line_range_from_input(r#"{"path":"a.py","offset":120,"limit":201}"#),
            Some(":120-320".to_string())
        );
        assert_eq!(format_elapsed_clock_ms(14_000), "14.0s");
        assert_eq!(format_elapsed_clock_ms(132_000), "2m 12s");
    }

    #[test]
    fn agent_surface_visibility_and_grouping_helpers_honor_config() {
        let cfg = AgentHarnessSettings::default();
        let mut surface = AgentSurfaceConfig::default();

        assert_eq!(
            effective_thinking_visibility_for_surface(AgentBackend::Emu, &cfg, &surface),
            ThinkingVisibility::Collapsed
        );
        surface.thinking_style = AgentThinkingStyle::Expanded;
        assert_eq!(
            effective_thinking_visibility_for_surface(AgentBackend::Emu, &cfg, &surface),
            ThinkingVisibility::Expanded
        );
        surface.thinking_style = AgentThinkingStyle::Hidden;
        assert_eq!(
            effective_thinking_visibility_for_surface(AgentBackend::Emu, &cfg, &surface),
            ThinkingVisibility::Hidden
        );

        // `surface.thinking_style` is the single source of truth even if legacy flags disagree.
        let mut stale_cfg = AgentHarnessSettings {
            thinking_visibility: ThinkingVisibility::Hidden,
            ..AgentHarnessSettings::default()
        };
        stale_cfg.pi.hide_thinking_block = true;
        stale_cfg.pi.model.expand_thinking_blocks = true;
        for collapsed_style in [
            AgentThinkingStyle::TernNarrative,
            AgentThinkingStyle::CollapsiblePill,
            AgentThinkingStyle::Hairline,
        ] {
            surface.thinking_style = collapsed_style;
            assert_eq!(
                effective_thinking_visibility_for_surface(AgentBackend::Emu, &stale_cfg, &surface),
                ThinkingVisibility::Collapsed
            );
        }
        surface.thinking_style = AgentThinkingStyle::Expanded;
        assert_eq!(
            effective_thinking_visibility_for_surface(AgentBackend::Emu, &stale_cfg, &surface),
            ThinkingVisibility::Expanded
        );
        surface.thinking_style = AgentThinkingStyle::Hidden;
        assert_eq!(
            effective_thinking_visibility_for_surface(AgentBackend::Emu, &stale_cfg, &surface),
            ThinkingVisibility::Hidden
        );

        surface.tool_display_mode = AgentToolDisplayMode::Verbose;
        assert!(!effective_auto_fold_tools(&cfg, &surface));
        surface.tool_display_mode = AgentToolDisplayMode::Compact;
        assert!(effective_auto_fold_tools(&cfg, &surface));
        surface.tool_display_mode = AgentToolDisplayMode::Hidden;
        assert!(!effective_auto_fold_tools(&cfg, &surface));

        let r1 = Uuid::new_v4();
        let r2 = Uuid::new_v4();
        let snap = AgentTranscriptState {
            items: vec![
                TranscriptItem::ToolCall {
                    id: r1,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "a.rs".to_string(),
                    input: "{}".to_string(),
                    output: Some("x".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 1,
                    duration_ms: Some(10),
                },
                TranscriptItem::ToolCall {
                    id: r2,
                    call_id: None,
                    name: "read".to_string(),
                    summary: "b.rs".to_string(),
                    input: "{}".to_string(),
                    output: Some("y".to_string()),
                    status: ToolCallStatus::Succeeded,
                    collapsed: true,
                    started_ms: 2,
                    duration_ms: Some(15),
                },
            ],
            ..AgentTranscriptState::default()
        };

        // Hidden tool display suppresses all tool calls
        let hidden = group_transcript_entries_with_surface(
            &snap,
            false,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
            true,
            AgentToolDisplayMode::Hidden,
        );
        assert!(hidden.is_empty());

        // Disabling group_file_reads keeps individual read items separate
        let ungrouped = group_transcript_entries_with_surface(
            &snap,
            false,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
            false,
            AgentToolDisplayMode::TernInline,
        );
        assert_eq!(
            ungrouped,
            vec![TranscriptRenderEntry::Single(0), TranscriptRenderEntry::Single(1)]
        );
    }

    #[test]
    fn parse_inline_unified_diff_lines_tracks_hunk_line_numbers() {
        let raw = "--- a/foo.rs\n+++ b/foo.rs\n@@ -10,3 +10,3 @@\n ctx\n-old_val\n+new_val\n";
        let lines = parse_inline_unified_diff_lines(raw);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].kind, DiffLineKind::HunkHeader);
        assert_eq!(lines[1].kind, DiffLineKind::Context);
        assert_eq!(lines[1].old_line, Some(10));
        assert_eq!(lines[1].new_line, Some(10));
        assert_eq!(lines[2].kind, DiffLineKind::Removed);
        assert_eq!(lines[2].old_line, Some(11));
        assert_eq!(lines[2].new_line, None);
        assert_eq!(lines[3].kind, DiffLineKind::Added);
        assert_eq!(lines[3].old_line, None);
        assert_eq!(lines[3].new_line, Some(11));
    }

    #[test]
    fn context_ring_tone_bucket_follows_gentle_thresholds() {
        assert_eq!(context_ring_tone_bucket(0.0), ContextMeterTone::Healthy);
        assert_eq!(context_ring_tone_bucket(0.699), ContextMeterTone::Healthy);
        assert_eq!(context_ring_tone_bucket(0.70), ContextMeterTone::Warning);
        assert_eq!(context_ring_tone_bucket(0.899), ContextMeterTone::Warning);
        assert_eq!(context_ring_tone_bucket(0.90), ContextMeterTone::Critical);
        assert_eq!(context_ring_tone_bucket(1.0), ContextMeterTone::Critical);
    }

    #[test]
    fn tool_step_tone_assigns_distinct_category_colors() {
        for bt in [BezelTheme::dark(), BezelTheme::light()] {
            let shell = tool_step_tone(ToolCategory::Bash, &bt);
            let read = tool_step_tone(ToolCategory::Read, &bt);
            let search = tool_step_tone(ToolCategory::Search, &bt);
            let edit = tool_step_tone(ToolCategory::Edit, &bt);
            let subagent = tool_step_tone(ToolCategory::Subagent, &bt);
            let mcp = tool_step_tone(ToolCategory::Mcp, &bt);
            let plan = tool_step_tone(ToolCategory::Plan, &bt);
            let other = tool_step_tone(ToolCategory::Other, &bt);

            assert_eq!(read, search);
            assert_eq!(subagent, mcp);
            assert_eq!(mcp, plan);
            assert_eq!(plan, other);

            assert_ne!(shell, read);
            assert_ne!(shell, edit);
            assert_ne!(shell, subagent);
            assert_ne!(read, edit);
            assert_ne!(read, subagent);
            assert_ne!(edit, subagent);
        }
    }

    #[test]
    fn diff_stat_counts_computes_additions_and_deletions() {
        // Explicit inline_diff counts take priority
        let meta_explicit = ToolCallMetadata {
            category: ToolCategory::Edit,
            inline_diff: Some(ToolInlineDiff {
                path: "src/lib.rs".to_string(),
                additions: 12,
                deletions: 3,
                unified_diff: String::new(),
            }),
            ..ToolCallMetadata::default()
        };
        assert_eq!(diff_stat_counts(&meta_explicit, None), Some((12, 3)));

        // Falls back to parsing unified_diff when explicit counts are zero
        let meta_parsed = ToolCallMetadata {
            category: ToolCategory::Edit,
            inline_diff: Some(ToolInlineDiff {
                path: "src/lib.rs".to_string(),
                additions: 0,
                deletions: 0,
                unified_diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,3 @@\n ctx\n-old\n+new1\n+new2\n".to_string(),
            }),
            ..ToolCallMetadata::default()
        };
        assert_eq!(diff_stat_counts(&meta_parsed, None), Some((2, 1)));

        // Falls back to unified diff text in tool output for Edit category
        let meta_output_diff = ToolCallMetadata {
            category: ToolCategory::Edit,
            ..ToolCallMetadata::default()
        };
        let raw_out = "--- a/a.rs\n+++ b/a.rs\n@@ -5,2 +5,1 @@\n-removed_a\n-removed_b\n+added_a\n";
        assert_eq!(diff_stat_counts(&meta_output_diff, Some(raw_out)), Some((1, 2)));

        // Non-diff output returns None
        assert_eq!(diff_stat_counts(&meta_output_diff, Some("Updated file")), None);
    }

    #[test]
    fn should_skip_empty_assistant_item_skips_finished_empty_only() {
        let empty_asst = TranscriptItem::AssistantText {
            id: Uuid::new_v4(),
            text: "   \n\t  ".to_string(),
        };
        let non_empty_asst = TranscriptItem::AssistantText {
            id: Uuid::new_v4(),
            text: "Done!".to_string(),
        };
        let tool_item = TranscriptItem::ToolCall {
            id: Uuid::new_v4(),
            call_id: None,
            name: "read".to_string(),
            summary: "a.rs".to_string(),
            input: "{}".to_string(),
            output: None,
            status: ToolCallStatus::Succeeded,
            collapsed: true,
            started_ms: 3,
            duration_ms: Some(10),
        };

        assert!(should_skip_empty_assistant_item(&empty_asst, false));
        assert!(!should_skip_empty_assistant_item(&empty_asst, true));
        assert!(!should_skip_empty_assistant_item(&non_empty_asst, false));
        assert!(!should_skip_empty_assistant_item(&non_empty_asst, true));
        assert!(!should_skip_empty_assistant_item(&tool_item, false));
    }

    #[test]
    fn transcript_rhythm_and_effort_accent_helpers_match_spec() {
        assert_eq!(
            transcript_row_gap_px(
                TranscriptRowKind::Tool,
                TranscriptRowKind::Tool,
                AgentLayoutDensity::Balanced
            ),
            4.0
        );
        assert_eq!(
            transcript_row_gap_px(
                TranscriptRowKind::ProseOrOther,
                TranscriptRowKind::Tool,
                AgentLayoutDensity::Balanced
            ),
            12.0
        );
        assert_eq!(
            transcript_row_gap_px(
                TranscriptRowKind::Tool,
                TranscriptRowKind::UserPrompt,
                AgentLayoutDensity::Balanced
            ),
            22.0
        );
        assert_eq!(
            transcript_row_gap_px(
                TranscriptRowKind::ProseOrOther,
                TranscriptRowKind::UserPrompt,
                AgentLayoutDensity::Comfortable
            ),
            26.0
        );

        let dark_bt = BezelTheme::dark();
        assert_eq!(
            effort_accent_color(PiThinkingLevel::Off, &dark_bt),
            dark_bt.border_strong
        );
        assert_eq!(
            effort_accent_color(PiThinkingLevel::Medium, &dark_bt),
            dark_bt.accent
        );
        assert_ne!(
            effort_accent_color(PiThinkingLevel::Low, &dark_bt),
            effort_accent_color(PiThinkingLevel::High, &dark_bt)
        );
        assert_ne!(
            effort_accent_color(PiThinkingLevel::High, &dark_bt),
            effort_accent_color(PiThinkingLevel::XHigh, &dark_bt)
        );
        assert_eq!(
            effort_accent_color(PiThinkingLevel::XHigh, &dark_bt),
            effort_accent_color(PiThinkingLevel::Max, &dark_bt)
        );
    }

    #[test]
    fn worker_duration_formatting_matches_reference() {
        assert_eq!(format_worker_elapsed(0), "0s");
        assert_eq!(format_worker_elapsed(450), "450ms");
        assert_eq!(format_worker_elapsed(45_000), "45s");
        assert_eq!(format_worker_elapsed(102_000), "1m 42s");
        assert_eq!(format_worker_elapsed(523_000), "8m 43s");
        assert_eq!(format_worker_elapsed(1_719_000), "28m 39s");
        assert_eq!(format_worker_elapsed(3_900_000), "1h 5m");

    }

    #[test]
    fn worker_strips_preserve_card_width_for_horizontal_scrolling() {
        let full = Some(gpui::Length::Definite(gpui::relative(1.0)));
        let bento_w = Some(gpui::Length::Definite(px(WORKER_BENTO_CARD_MIN_W_PX).into()));
        let dock_w = Some(gpui::Length::Definite(px(WORKER_DOCK_CARD_MIN_W_PX).into()));

        let mut track = worker_horizontal_scroll_track();
        assert_eq!(track.style().min_size.width, full);
        assert_eq!(track.style().flex_shrink, Some(0.0));
        assert_eq!(track.style().flex_direction, Some(gpui::FlexDirection::Row));

        let mut bento_cell = worker_bento_cell_shell(1);
        assert_eq!(bento_cell.style().flex_grow, Some(1.0));
        assert_eq!(bento_cell.style().flex_shrink, Some(0.0));
        assert_eq!(bento_cell.style().flex_basis, bento_w);
        assert_eq!(bento_cell.style().min_size.width, bento_w);

        let mut dock_card = worker_dock_card_shell(2);
        assert_eq!(dock_card.style().flex_grow, Some(1.0));
        assert_eq!(dock_card.style().flex_shrink, Some(0.0));
        assert_eq!(dock_card.style().flex_basis, dock_w);
        assert_eq!(dock_card.style().min_size.width, dock_w);
    }

    #[test]
    fn parse_subagent_task_header_info_extracts_count_and_background_flag() {
        let multi_bg = r#"{"background":true,"tasks":[{"id":"a"},{"id":"b"},{"id":"c"}]}"#;
        assert_eq!(parse_subagent_task_header_info(multi_bg), (3, true));

        let single_fg = r#"{"subagent_type":"explorer","prompt":"scan"}"#;
        assert_eq!(parse_subagent_task_header_info(single_fg), (1, false));

        let single_bg = r#"{"run_in_background":true,"prompt":"audit"}"#;
        assert_eq!(parse_subagent_task_header_info(single_bg), (1, true));
    }

    #[test]
    fn parse_artifact_tool_call_handles_saved_output_inline_formats_and_non_artifacts() {
        let output = "Saved artifact \"chart-render-demo\" v1 (svg): /Users/test/.omp/agent/sessions/s1/omp-artifacts/chart-render-demo/v1.svg\nShown in the Tern viewer beside the conversation.";
        let parsed = parse_artifact_tool_call("artifact", "artifact", "{}", Some(output))
            .expect("artifact tool should parse");
        assert_eq!(parsed.title, "chart-render-demo");
        assert_eq!(parsed.version.as_deref(), Some("v1"));
        assert_eq!(parsed.format, "svg");
        assert_eq!(
            parsed.file_path,
            Some(PathBuf::from(
                "/Users/test/.omp/agent/sessions/s1/omp-artifacts/chart-render-demo/v1.svg"
            ))
        );
        assert!(parsed.inline_content.is_none());

        let svg_input = r#"{"title":"Revenue Bar","format":"svg","content":"<svg viewBox='0 0 100 50'><rect width='50' height='20'/></svg>"}"#;
        let inline_svg = parse_artifact_tool_call("create_artifact", "", svg_input, None)
            .expect("inline svg artifact");
        assert_eq!(inline_svg.title, "Revenue Bar");
        assert_eq!(inline_svg.format, "svg");
        assert!(inline_svg.inline_content.as_deref().is_some_and(|s| s.contains("<svg")));

        let mermaid_input = r#"{"name":"Auth Flow","type":"mermaid","source":"graph TD\nA-->B"}"#;
        let mermaid = parse_artifact_tool_call("artifact", "", mermaid_input, None)
            .expect("mermaid artifact");
        assert_eq!(mermaid.title, "Auth Flow");
        assert_eq!(mermaid.format, "mermaid");
        assert_eq!(mermaid.inline_content.as_deref(), Some("graph TD\nA-->B"));

        let chart_input = r#"{"title":"Latency","kind":"vega-lite","spec":{"mark":"bar"}}"#;
        let chart = parse_artifact_tool_call("artifact", "", chart_input, None)
            .expect("vega-lite chart artifact");
        assert_eq!(chart.title, "Latency");
        assert_eq!(chart.format, "vega-lite");
        assert!(chart.inline_content.as_deref().is_some_and(|s| s.contains("\"bar\"")));

        assert!(parse_artifact_tool_call("bash", "ls -la", "{}", Some("ok")).is_none());
        assert!(parse_artifact_tool_call("read", "src/main.rs", "{}", None).is_none());
    }

    #[test]
    fn svg_needs_light_canvas_distinguishes_dark_ink_from_dark_themed_svgs() {
        let dark_ink_transparent = r##"<svg viewBox="0 0 200 100"><line x1="0" y1="80" x2="200" y2="80" stroke="#111"/><text x="10" y="20" fill="black">Q1</text></svg>"##;
        assert!(svg_needs_light_canvas(dark_ink_transparent));

        let dark_themed = r##"<svg viewBox="0 0 200 100"><rect x="0" y="0" width="100%" height="100%" fill="#17181c"/><text x="10" y="20" fill="#e2e8f0">Q1</text></svg>"##;
        assert!(!svg_needs_light_canvas(dark_themed));

        let light_ink_transparent = r##"<svg viewBox="0 0 200 100"><path d="M0 0 L100 50" stroke="#38bdf8" fill="none"/><text x="10" y="20" fill="#f8fafc">Q1</text></svg>"##;
        assert!(!svg_needs_light_canvas(light_ink_transparent));

        let self_white_bg = r##"<svg viewBox="0 0 200 100"><rect width="100%" height="100%" fill="#ffffff"/><text x="10" y="20" fill="#000">Q1</text></svg>"##;
        assert!(!svg_needs_light_canvas(self_white_bg));
    }

    #[test]
    fn adapt_svg_for_dark_canvas_strips_white_bg_remaps_inks_and_preserves_data_colors() {
        let iris_chart = r##"<svg viewBox="0 0 700 450">
            <rect width="100%" height="100%" fill="#ffffff"/>
            <text x="350" y="36" fill="#111827">Iris observations by species</text>
            <text x="350" y="58" fill="#6b7280">50 records for each species</text>
            <line x1="90" y1="360" x2="640" y2="360" stroke="#e5e7eb"/>
            <line x1="90" y1="360" x2="90" y2="100" stroke="#374151"/>
            <rect x="130" y="130" width="120" height="230" fill="#4f7d96"/>
            <text x="190" y="380">Setosa</text>
        </svg>"##;

        let adapted = adapt_svg_for_dark_canvas(iris_chart);
        assert!(adapted.contains(r##"fill="transparent""##));
        assert!(!adapted.contains(r##"fill="#ffffff""##));
        assert!(adapted.contains(r##"fill="#e4e7ee""##));
        assert!(adapted.contains(r##"fill="#9ca3af""##));
        assert!(adapted.contains(r##"stroke="#2c303a""##));
        assert!(adapted.contains(r##"stroke="#e4e7ee""##));
        // Real chromatic bar color stays 100% untouched
        assert!(adapted.contains(r##"fill="#4f7d96""##));
        // Un-filled `<text>` gets crisp light default fill
        assert!(adapted.contains(r##"<text x="190" y="380" fill="#e4e7ee">Setosa</text>"##));

        // Already dark-themed SVG is preserved untouched
        let dark_themed = r##"<svg viewBox="0 0 200 100"><rect x="0" y="0" width="100%" height="100%" fill="#17181c"/><text x="10" y="20" fill="#e2e8f0">Q1</text></svg>"##;
        assert_eq!(adapt_svg_for_dark_canvas(dark_themed), dark_themed);
    }

    #[test]
    fn thinking_markdown_helpers_clean_headings_bold_and_code() {
        assert_eq!(
            parse_thinking_heading_line("**Considering the chart type**"),
            Some("Considering the chart type")
        );
        assert_eq!(
            parse_thinking_heading_line("### Next step"),
            Some("Next step")
        );
        assert_eq!(
            parse_thinking_heading_line("Normal sentence with **bold** inside."),
            None
        );

        let runs = parse_thinking_inline_segments(
            "Check **Iris dataset** in `chart.svg` before __rendering__.",
        );
        assert_eq!(
            runs,
            vec![
                ThinkingInlineSegment::Plain("Check "),
                ThinkingInlineSegment::Bold("Iris dataset"),
                ThinkingInlineSegment::Plain(" in "),
                ThinkingInlineSegment::Code("chart.svg"),
                ThinkingInlineSegment::Plain(" before "),
                ThinkingInlineSegment::Bold("rendering"),
                ThinkingInlineSegment::Plain("."),
            ]
        );
    }

    #[test]
    fn emu_builtin_backend_branding_preserves_cli_binary_names() {
        assert_eq!(AgentBackend::default(), AgentBackend::Omp);
        assert_eq!(AgentBackend::Omp.display_name(), "OMP");
        assert_eq!(AgentBackend::Omp.short_label(), "OMP");
        assert_eq!(AgentBackend::Omp.binary_name(), "omp");
        assert_eq!(
            composer_placeholder_for_backend(AgentBackend::Omp),
            "Ask OMP…  / commands, @ files"
        );
        assert_eq!(AgentBackend::Emu.display_name(), "Emu");
        assert_eq!(AgentBackend::Emu.short_label(), "Emu");
        assert_eq!(AgentBackend::Emu.binary_name(), "pi");
        assert_eq!(
            composer_placeholder_for_backend(AgentBackend::Emu),
            "Ask Emu…  / commands, @ files"
        );
    }

    #[test]
    fn composer_and_worker_cost_formatting_includes_subagents() {
        assert_eq!(
            format_composer_cost_parts(0.0, 0.0),
            ("$0.00".to_string(), "($0.00)".to_string())
        );
        assert_eq!(
            format_composer_cost_parts(5.36, 0.88),
            ("$5.36".to_string(), "($0.88)".to_string())
        );
        assert_eq!(
            format_composer_cost_parts(f64::NAN, -1.0),
            ("$0.00".to_string(), "($0.00)".to_string())
        );
        assert_eq!(format_worker_cost_compact(0.0), "$0.00");
        assert_eq!(format_worker_cost_compact(0.004), "$0.004");
        assert_eq!(format_worker_cost_compact(0.42), "$0.42");
        assert_eq!(
            format_cost_pill_tooltip(1.25, 0.42, 2),
            "Main: $1.25 · Subagents (2): $0.42 · Total: $1.67 · Usage (/usage)"
        );
    }

    #[test]
    fn agent_glass_uses_window_and_backdrop_only() {
        let default_tint = AgentSurfaceConfig::default().backdrop_tint;
        assert_eq!(agent_pane_alpha(true, 0.78, default_tint), 0.0);
        for tint in [15, 35, 60, 100] {
            assert_eq!(agent_pane_alpha(true, 0.78, tint), f32::from(tint) / 100.0);
        }
        assert_eq!(agent_pane_alpha(true, 1.0, 0), 1.0);
        assert_eq!(agent_pane_alpha(false, 0.78, 0), 1.0);
    }

    #[test]
    fn default_agent_surface_palette_follows_global_bezel_theme() {
        let surface = AgentSurfaceConfig::default();
        let dark_ocean = crate::theme::bezel_theme_from_settings(&term_core::AppSettings {
            appearance_mode: term_core::AppearanceMode::Dark,
            m3_theme: "ocean".to_string(),
            ..term_core::AppSettings::default()
        });
        let light_forest = crate::theme::bezel_theme_from_settings(&term_core::AppSettings {
            appearance_mode: term_core::AppearanceMode::Light,
            m3_theme: "forest".to_string(),
            ..term_core::AppSettings::default()
        });
        let p_dark = resolve_agent_surface_palette(&surface, &dark_ocean);
        let p_light = resolve_agent_surface_palette(&surface, &light_forest);
        assert_eq!(p_dark.root_bg, dark_ocean.bg);
        assert_eq!(p_dark.card_bg, dark_ocean.surface);
        assert_eq!(p_light.root_bg, light_forest.bg);
        assert_eq!(p_light.card_bg, light_forest.surface);
        assert_ne!(p_dark.root_bg, p_light.root_bg);
    }

    #[test]
    fn transcript_codemode_success_stays_out_of_expanded_runs_and_live_worker_rows() {
        use ToolCallStatus::{Failed, Running, Succeeded};

        let mut worker = AgentSubagentSummary::new("w".to_string(), "Worker".to_string(), Succeeded);
        worker.steps = [
            ("bash", Succeeded),
            ("edit", Succeeded),
            ("CodeMode run", Succeeded),
            ("codemode", Failed),
            ("codemode", Running),
        ]
        .into_iter()
        .map(|(label, status)| AgentWorkerStep {
            call_id: None,
            label: label.into(),
            status,
            detail: None,
            timestamp_ms: worker.started_ms,
        })
        .collect();
        let mut snap = build_subagent_transcript_snapshot(&worker);
        let group = |snap: &AgentTranscriptState, mode| {
            group_transcript_entries_with_surface(
                snap,
                mode == AgentToolDisplayMode::Compact,
                true,
                &HashSet::new(),
                ThinkingVisibility::Collapsed,
                true,
                mode,
            )
        };
        let visible = |snap: &AgentTranscriptState, mode| {
            group(snap, mode)
                .iter()
                .flat_map(TranscriptRenderEntry::visible_indices)
                .copied()
                .collect::<Vec<_>>()
        };
        assert!(matches!(
            group(&snap, AgentToolDisplayMode::Compact).first(),
            Some(TranscriptRenderEntry::FoldedToolRun { indices, .. }) if indices == &[0, 1]
        ));
        assert_eq!(visible(&snap, AgentToolDisplayMode::Compact), [0, 1, 3, 4]);
        snap.status = AgentRunStatus::Running;
        assert_eq!(visible(&snap, AgentToolDisplayMode::TernInline), [0, 1, 3, 4]);
        assert_eq!(visible(&snap, AgentToolDisplayMode::Verbose), [0, 1, 2, 3, 4]);
        assert!(visible(&snap, AgentToolDisplayMode::Hidden).is_empty());
    }

    #[test]
    fn running_reads_stay_visible_until_they_finish() {
        let mut snap = AgentTranscriptState::default();
        for status in [ToolCallStatus::Succeeded, ToolCallStatus::Running] {
            snap.items.push(TranscriptItem::ToolCall {
                id: Uuid::new_v4(),
                call_id: None,
                name: "read".into(),
                summary: "lib.rs".into(),
                input: "{}".into(),
                output: None,
                status,
                collapsed: true,
                started_ms: 1,
                duration_ms: None,
            });
        }
        let entries = group_transcript_entries(
            &snap,
            true,
            false,
            &HashSet::new(),
            ThinkingVisibility::Collapsed,
        );
        assert_eq!(
            entries,
            vec![
                TranscriptRenderEntry::Single(0),
                TranscriptRenderEntry::Single(1)
            ]
        );
    }

    #[test]
    fn model_picker_respects_drawer_and_composer_space() {
        assert_eq!(inline_drawer_width(true, true), 0.0);
        assert!(fits_anchored_picker(
            860.0 - inline_drawer_width(false, false),
            640.0
        ));
        assert!(fits_anchored_picker(
            850.0 - inline_drawer_width(false, true),
            640.0
        ));
        assert!(!fits_anchored_picker(820.0, 420.0));
        assert!(!fits_anchored_picker(380.0, 680.0));
    }

    #[test]
    fn worker_log_follow_respects_scrollback_and_labels_counts() {
        assert!(follows_worker_tail(0.0, 0.0));
        assert!(follows_worker_tail(400.0, -398.0));
        assert!(!follows_worker_tail(400.0, -120.0));
        assert_eq!(job_output_title(true, 1), "Live output · 1 line");
        assert_eq!(job_output_title(false, 12), "Output · 12 lines");
    }

    #[test]
    fn worker_summary_keeps_failures_visible_and_live_tools_take_priority() {
        let mut agent =
            AgentSubagentSummary::new("a".into(), "scout".into(), ToolCallStatus::Running);
        agent.current_tool = Some("read src/lib.rs".into());
        agent.output_log = "old".into();
        let mut job = agent.clone();
        job.kind = AgentWorkerKind::BackgroundJob;
        job.status = ToolCallStatus::Failed;
        job.exit_code = Some(17);
        assert_eq!(worker_activity(&agent), "read src/lib.rs");
        assert_eq!(worker_activity(&job), "old");
        assert_eq!(worker_status_label(&job), "Failed · exit 17");
        assert_eq!(worker_summary(&[agent, job]), "1 agent running · 1 failed");
    }

    #[test]
    fn pi_extension_ui_select_card_styles_enforce_wrapping_and_prevent_horizontal_overflow() {
        let bt = crate::theme::bezel_theme_from_settings(&term_core::AppSettings::default());
        let zero = Some(gpui::Length::Definite(px(0.0).into()));
        let full = Some(gpui::Length::Definite(gpui::relative(1.0)));

        let mut card = pi_ui_card_shell(&bt);
        assert_eq!(card.style().size.width, full);
        assert_eq!(card.style().min_size.width, zero);
        assert_eq!(card.style().overflow.x, Some(gpui::Overflow::Hidden));

        let mut header = pi_ui_select_header_row();
        assert_eq!(header.style().size.width, full);
        assert_eq!(header.style().min_size.width, zero);
        assert_eq!(header.style().align_items, Some(gpui::AlignItems::Center));

        let mut wrap_title = pi_ui_wrapping_title(&bt);
        assert_eq!(wrap_title.style().size.width, full);
        assert_eq!(wrap_title.style().min_size.width, zero);

        let mut msg = pi_ui_wrapping_message(&bt);
        assert_eq!(msg.style().size.width, full);
        assert_eq!(msg.style().min_size.width, zero);

        let mut opts_list = pi_ui_select_options_list();
        assert_eq!(opts_list.style().size.width, full);
        assert_eq!(opts_list.style().min_size.width, zero);
        assert_eq!(opts_list.style().flex_direction, Some(gpui::FlexDirection::Column));

        let mut row = pi_ui_select_option_row(
            SharedString::from("test-row"),
            true,
            bt.element_hover,
            &bt,
        );
        assert_eq!(row.style().size.width, full);
        assert_eq!(row.style().min_size.width, zero);
        assert_eq!(row.style().overflow.x, Some(gpui::Overflow::Hidden));

        let mut input_frame = pi_ui_input_frame(true, false, &bt);
        assert_eq!(input_frame.style().size.width, full);
        assert_eq!(input_frame.style().min_size.width, zero);
        assert_eq!(
            input_frame.style().min_size.height,
            Some(gpui::Length::Definite(px(38.0).into()))
        );

        let mut editor_frame = pi_ui_input_frame(false, true, &bt);
        assert_eq!(
            editor_frame.style().min_size.height,
            Some(gpui::Length::Definite(px(94.0).into()))
        );

        assert_eq!(
            parse_pi_ui_step_badge("[1/3] Which database?"),
            (Some((1, 3)), "Which database?")
        );
        assert_eq!(
            parse_pi_ui_step_badge("[2/2] App name?"),
            (Some((2, 2)), "App name?")
        );
        assert_eq!(
            parse_pi_ui_step_badge("Plain question?"),
            (None, "Plain question?")
        );
        assert_eq!(
            parse_pi_ui_step_badge("[0/3] Invalid"),
            (None, "[0/3] Invalid")
        );
        assert_eq!(
            parse_pi_ui_step_badge("[3/2] Invalid"),
            (None, "[3/2] Invalid")
        );

        let opts_with_other = vec![
            "Postgres".to_string(),
            "SQLite".to_string(),
            "Other\u{2026}".to_string(),
        ];
        let (selectable, allows_custom) = split_select_custom_option(&opts_with_other);
        assert_eq!(selectable, &["Postgres".to_string(), "SQLite".to_string()]);
        assert!(allows_custom);

        let opts_strict = vec!["Allow".to_string(), "Deny".to_string()];
        let (strict_sel, strict_custom) = split_select_custom_option(&opts_strict);
        assert_eq!(strict_sel, &["Allow".to_string(), "Deny".to_string()]);
        assert!(!strict_custom);

        assert_eq!(pi_ui_cancel_button_label(Some((1, 3))), "Skip");
        assert_eq!(pi_ui_cancel_button_label(None), "Cancel");
    }

    #[test]
    fn worker_inspector_layout_fills_viewport_and_falls_back_to_command_label() {
        let zero = Some(gpui::Length::Definite(px(0.0).into()));
        let full = Some(gpui::Length::Definite(gpui::relative(1.0)));

        let mut scroll_body = worker_inspector_scroll_body(1, 20.0);
        assert_eq!(scroll_body.style().size.width, full);
        assert_eq!(scroll_body.style().flex_grow, Some(1.0));
        assert_eq!(scroll_body.style().min_size.height, zero);

        let mut sections = worker_inspector_sections_container(Some(840.0));
        assert_eq!(sections.style().size.width, full);
        assert_eq!(sections.style().min_size.width, zero);

        let mut worker = AgentSubagentSummary::new(
            "bash-7".to_string(),
            "bash".to_string(),
            ToolCallStatus::Running,
        );
        worker.kind = AgentWorkerKind::BackgroundJob;
        worker.label = Some("bash-7".to_string());
        assert_eq!(effective_bg_job_command(&worker), None);

        worker.label = Some("pytest -q tests/".to_string());
        assert_eq!(effective_bg_job_command(&worker), Some("pytest -q tests/"));

        worker.prompt = Some("pytest -v tests/test_core.py".to_string());
        assert_eq!(
            effective_bg_job_command(&worker),
            Some("pytest -v tests/test_core.py")
        );

        assert_eq!(format_compact_byte_count(512), "512 B");
        assert_eq!(format_compact_byte_count(2_048), "2.0 KB");
        assert_eq!(format_compact_byte_count(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn pi_status_separator_glyph_respects_all_symbol_presets() {
        assert_eq!(pi_status_separator_glyph("Thin chevron", "Unicode"), "›");
        assert_eq!(pi_status_separator_glyph("Thin chevron", "ASCII"), ">");
        assert_eq!(pi_status_separator_glyph("Thin chevron", "Minimal"), "·");
        assert_eq!(pi_status_separator_glyph("Powerline", "Nerd Font"), "");
        assert_eq!(pi_status_separator_glyph("Powerline", "Unicode"), "▶");
        assert_eq!(pi_status_separator_glyph("Powerline", "ASCII"), ">");
        assert_eq!(pi_status_separator_glyph("Dot", "Nerd Font"), "•");
        assert_eq!(pi_status_separator_glyph("Dot", "Minimal"), " ");
        assert_eq!(pi_status_separator_glyph("Dot", "ASCII"), ".");
        assert_eq!(pi_status_separator_glyph("None", "Unicode"), " ");
    }

    #[test]
    fn floating_composer_respects_narrow_and_full_width_preferences() {
        use term_core::AgentTranscriptWidth;
        let mut surface = AgentSurfaceConfig::default();
        assert_eq!(composer_max_width(&surface), Some(COLUMN_MAX_W));
        surface.transcript_width = AgentTranscriptWidth::Narrow;
        assert_eq!(composer_max_width(&surface), surface.transcript_width.max_width_px());
        surface.transcript_width = AgentTranscriptWidth::Full;
        assert_eq!(composer_max_width(&surface), None);
        surface.transcript_width = AgentTranscriptWidth::Wide;
        surface.composer_shape = AgentComposerShape::StatusBand;
        assert_eq!(composer_max_width(&surface), surface.transcript_width.max_width_px());
    }

    #[test]
    fn composer_todo_popover_summary_and_width_helpers() {
        let steps = vec![
            PlanStep {
                id: "1".to_string(),
                label: "[Build] Compile crate".to_string(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                id: "2".to_string(),
                label: "[Build] Wire popover UI".to_string(),
                status: PlanStepStatus::InProgress,
            },
            PlanStep {
                id: "3".to_string(),
                label: "[Verify] Run clippy".to_string(),
                status: PlanStepStatus::Pending,
            },
        ];
        let summary = summarize_plan_steps(&steps);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.skipped, 0);
        assert!(summary.has_active);
        assert!(!summary.all_done);
        assert_eq!(summary.preview_label.as_deref(), Some("Wire popover UI"));

        let done_steps = vec![
            PlanStep {
                id: "1".to_string(),
                label: "First".to_string(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                id: "2".to_string(),
                label: "Second".to_string(),
                status: PlanStepStatus::Skipped,
            },
        ];
        let done_summary = summarize_plan_steps(&done_steps);
        assert!(done_summary.all_done);
        let split = TaskLayout::new(280.0, 360.0, true);
        assert!(split.count_only);
        assert_eq!(split.body_height, 130.0);
        let tall = TaskLayout::new(280.0, 800.0, false);
        assert!(!tall.count_only);
        assert_eq!(tall.body_height, 320.0);
        assert_eq!(todo_popover_width(180.0, 0.0, 12.0, 760.0), 156.0);
        assert_eq!(
            done_summary.preview_label.as_deref(),
            Some("1 completed, 1 skipped")
        );

        // Cap wide popovers, but respect narrower columns and open drawers.
        assert_eq!(todo_popover_width(1200.0, 0.0, 24.0, 760.0), 420.0);
        assert_eq!(todo_popover_width(600.0, 0.0, 20.0, 380.0), 380.0);
        assert_eq!(todo_popover_width(700.0, 310.0, 20.0, 760.0), 350.0);
        assert_eq!(todo_popover_width(240.0, 0.0, 20.0, 760.0), 200.0);
    }

    #[test]
    fn transcript_window_pins_find_history_until_latest_and_drops_stale_jumps() {
        let items: Vec<_> = (0..80)
            .map(|i| TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: format!("Reply {i}"),
            })
            .collect();
        let entries: Vec<_> = (0..items.len()).map(TranscriptRenderEntry::Single).collect();
        let target = find_transcript_matches(&items, "Reply 10")[0];
        let mut window = TranscriptWindow::latest();
        assert!(window.start_for(&entries[..64], &items) > 10);
        window.auto_follow = false;
        window.pending_scroll_item_id = Some(target);
        let start = window.start_for(&entries[..64], &items);
        assert!(start <= 10);
        window.pending_scroll_item_id = None;
        assert_eq!(window.start_for(&entries, &items), start);

        window.pending_scroll_item_id = Some(target);
        window.active_rail_prompt_id = Some(target);
        window.follow_latest();
        assert_eq!(
            window.start_for(&entries, &items),
            items.len() - DEFAULT_TRANSCRIPT_WINDOW_ENTRIES
        );
        assert!(window.active_rail_prompt_id.is_none());
        assert!(window.pending_scroll_item_id.is_none());
        assert_eq!(find_transcript_matches(&items, "Reply 10"), [target]);
    }

    #[test]
    fn transcript_windowing_and_prompt_rail_anchors_work_across_long_threads() {
        let mut items = Vec::new();
        let mut entries = Vec::new();
        for turn in 0..20 {
            let prompt_idx = items.len();
            items.push(TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: format!("Turn {}   fix   the\nbug", turn + 1),
                attachments: Vec::new(),
                timestamp_ms: 0,
            });
            entries.push(TranscriptRenderEntry::Single(prompt_idx));

            let reply_idx = items.len();
            items.push(TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: format!("Reply {}", turn + 1),
            });
            entries.push(TranscriptRenderEntry::Single(reply_idx));
        }

        let anchors = collect_prompt_rail_anchors(&entries, &items);
        assert_eq!(anchors.len(), 20);
        assert_eq!(anchors[0].turn_number, 1);
        assert_eq!(anchors[0].item_id, items[0].id());
        assert_eq!(anchors[0].preview, "Turn 1 fix the bug");
        assert_eq!(anchors[19].turn_number, 20);
        assert_eq!(anchors[19].item_id, items[38].id());

        // Window of 10 over 40 entries starts at 30 (which is a UserPrompt boundary).
        assert_eq!(compute_transcript_window_start(&entries, &items, 10), 30);
        // Window of 11 over 40 entries has raw_start=29 (AssistantText) -> snaps back to 28 (UserPrompt).
        assert_eq!(compute_transcript_window_start(&entries, &items, 11), 28);
        // Window larger than total entries starts at 0.
        assert_eq!(compute_transcript_window_start(&entries, &items, 100), 0);
    }

    #[test]
    fn prompt_previews_collapse_whitespace_and_truncate_by_character() {
        assert_eq!(truncate_single_line_preview("  a\n  你  b ", 3), "a 你…");
        assert_eq!(truncate_single_line_preview(" a  你  ", 3), "a 你");
        assert_eq!(truncate_single_line_preview("   ", 0), "");
    }

    #[test]
    fn local_history_keys_never_become_backend_resume_ids() {
        assert_eq!(backend_session_id("agent-pane-123"), None);
        assert_eq!(backend_session_id(""), None);
        assert_eq!(backend_session_id("cli-123").as_deref(), Some("cli-123"));
    }

    #[test]
    fn chat_model_is_frozen_across_default_changes_and_stale_turns() {
        let mut shared = AgentHarnessSettings::default();
        shared.pi.default_model = "openai-codex/gpt-5.4".into();
        let first = initial_chat_model(&shared);
        shared.pi.default_model = "claude-sonnet-4-6".into();
        let second = initial_chat_model(&shared);
        let snap = AgentTranscriptState {
            active_model: Some("old-turn".into()),
            ..Default::default()
        };
        assert_eq!(chat_model_id(first.as_ref(), &snap), "gpt-5.4");
        assert_eq!(chat_model_id(second.as_ref(), &snap), "claude-sonnet-4-6");
        assert_eq!(chat_model_id(None, &snap), "old-turn");
        let launch = chat_launch_config(shared.clone(), first.as_ref());
        assert_eq!(launch.pi.default_provider, "openai-codex");
        assert_eq!(launch.pi.default_model, "gpt-5.4");
        assert_eq!(shared.pi.default_model, "claude-sonnet-4-6");
        assert_eq!(
            term_core::pi_runtime::render_emu_settings_overlay_json(&launch.pi),
            term_core::pi_runtime::render_emu_settings_overlay_json(&shared.pi),
        );
        assert_eq!(
            term_core::pi_runtime::render_omp_config_overlay_yml(&launch.pi),
            term_core::pi_runtime::render_omp_config_overlay_yml(&shared.pi),
        );
    }

    #[test]
    fn automatic_and_routed_chat_launches_ignore_later_defaults() {
        let mut shared = AgentHarnessSettings::default();
        assert_eq!(initial_chat_model(&shared), None);
        shared.default_model = "openrouter/anthropic/claude-sonnet-4-6".into();
        let routed = initial_chat_model(&shared);
        shared.pi.default_model = "another-default".into();
        let auto = chat_launch_config(shared.clone(), None);
        assert!(auto.pi.default_model.is_empty());
        assert!(auto.pi.default_provider.is_empty());
        assert!(auto.default_model.is_empty());
        let launch = chat_launch_config(shared.clone(), routed.as_ref());
        assert_eq!(launch.pi.default_provider, "openrouter");
        assert_eq!(launch.pi.default_model, shared.default_model);
    }

    #[test]
    fn subagent_transcript_snapshot_synthesizes_stable_main_pipeline_items() {
        let mut worker = AgentSubagentSummary::new(
            "sub-1".to_string(),
            "Researcher".to_string(),
            ToolCallStatus::Succeeded,
        );
        worker.prompt = Some("Audit auth flow".to_string());
        worker.thinking_text = "Checking middleware first.".to_string();
        worker.steps = vec![
            AgentWorkerStep {
                call_id: None,
                label: "read".to_string(),
                status: ToolCallStatus::Succeeded,
                detail: Some("src/auth.rs".to_string()),
                timestamp_ms: 100,
            },
            AgentWorkerStep {
                call_id: None,
                label: "bash".to_string(),
                status: ToolCallStatus::Succeeded,
                detail: Some("cargo test".to_string()),
                timestamp_ms: 200,
            },
        ];
        worker.output_log = "All auth checks pass.".to_string();

        worker.steps[1].call_id = Some("call-2".to_string());
        let snap_a = build_subagent_transcript_snapshot(&worker);
        let mut trimmed = worker.clone();
        trimmed.steps.remove(0);
        assert_eq!(snap_a.items[3].id(), build_subagent_transcript_snapshot(&trimmed).items[2].id());
        let snap_b = build_subagent_transcript_snapshot(&worker);
        assert_eq!(snap_a.items.len(), 5);
        assert_eq!(snap_a.items[0].id(), snap_b.items[0].id());
        assert_eq!(snap_a.items[2].id(), snap_b.items[2].id());
        assert!(matches!(snap_a.items[0], TranscriptItem::UserPrompt { .. }));
        assert!(matches!(snap_a.items[1], TranscriptItem::Thinking { .. }));
        assert!(matches!(snap_a.items[2], TranscriptItem::ToolCall { .. }));
        assert!(matches!(snap_a.items[3], TranscriptItem::ToolCall { .. }));
        assert!(matches!(
            snap_a.items[4],
            TranscriptItem::AssistantText { .. }
        ));
    }
}
