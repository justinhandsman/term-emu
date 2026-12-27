pub mod agent;
pub mod files;
pub mod input;
pub mod layerfs;
pub mod notifications;
pub mod omp_config;
pub mod osc;
pub mod prompt_render;
pub mod selection;
pub mod settings;
pub mod split_tree;
pub mod terminal;
pub mod updater;
pub mod workspace;

pub use agent::{
    AcpAgentSession, AgentCompactionStatus, AgentConfigChoice, AgentConfigOption,
    AgentElicitationField, AgentElicitationPrompt, AgentInlineDiff, AgentPendingAlert,
    AgentPermissionOption, AgentPermissionPrompt, AgentPlanEntry, AgentQueuedMessage,
    AgentRetryStatus, AgentRunStatus, AgentSlashCommand, AgentSubagentWorker, AgentToolCall,
    AgentToolCategory, AgentToolStatus, AgentTranscriptItem, AgentTranscriptState,
    AgentUsageMetrics, ContextBreakdown, ContextSlice, ContextSliceRole, McpConfigScope,
    McpServerEntry, McpTransport, OmpShellLaunch, WordDiffSpan, WorkerRecentTool,
    apply_acp_method, build_omp_cli_command, compute_context_breakdown, compute_word_diff,
    discover_mcp_servers, encode_acp_mcp_servers, extract_subagent_workers, parse_mcp_config_json,
    parse_omp_shell_invocation, resolve_omp_binary,
};
pub use files::{
    FileEntry, FileViewerContent, collect_git_modified_paths, language_for_extension,
    list_directory, load_directory_for_viewer, load_file_for_viewer,
};
pub use input::{
    KeyInput, KeyModifiers, MouseAction, MouseButton, encode_key, encode_mouse, encode_paste,
    should_report_mouse,
};
pub use layerfs::{
    EPHEMERAL_SANDBOX_INSTALL_CMD, IsolationInfraStatus, LAYERFS_CALLER, LAYERFS_INSTALL_CMD,
    LayerFsFileChange, LayerFsWorkspaceInfo, build_isolation_mcp_servers, detect_isolation_infra,
    ensure_ephemeral_sandbox_gateway, ensure_layerfs_home_ready, isolation_env_vars,
    layerfs_branch_publish, layerfs_mount_isolated_workspace, layerfs_workspace_commit,
    layerfs_workspace_status, layerfs_workspace_unmount, sanitize_layerfs_ident,
};
pub use notifications::{
    AgentHookKind, AgentHookStatus, AgentNotification, DEFAULT_TOAST_DURATION_MS,
    IncomingHookPayload, MAX_NOTIFICATIONS, NOTIFICATION_SOUNDS, NotificationCenter,
    NotificationFilter, NotificationId, NotificationKind, NotificationOrigin, NotifySocketGuard,
    classify_notification_kind, default_notify_socket_path, deliver_os_notification,
    detect_all_agent_hooks, format_relative_time, install_agent_hook, normalize_agent_label,
    parse_agent_hook_payload, play_notification_sound, resolve_notify_binary_path,
    send_hook_notification, start_notify_listener, truncate_chars, uninstall_agent_hook,
};
pub use omp_config::{
    OmpLiveConfig, load_omp_live_config, parse_omp_config_list_json, reset_omp_config_value,
    set_omp_config_value,
};
pub use osc::{OscEvent, OscScanner, OscUrgency, SessionKind, classify_session, detect_agent_name};
pub use prompt_render::{
    PromptRenderContext, collect_prompt_render_context, native_prompt_config_path,
    read_native_prompt_config, render_ansi_prompt, run_render_prompt_cli, should_use_native_prompt,
    write_native_prompt_config,
};
pub use selection::{auto_scroll_delta, pixel_to_grid_point};
pub use settings::{
    AccentPreset, AgentBackdropStyle, AgentChatStyle, AgentComposerShape, AgentDensity,
    AgentDiffViewStyle, AgentHeroStyle, AgentInterfaceMode, AgentIsolationMode, AgentOpenPlacement,
    AgentToolDisplay, AgentTranscriptWidth, AgentUserBubbleStyle, AppSettings, AppearanceMode,
    BellBehavior, CloseOnExit, ColorAdjustments, CursorStyleSetting, CustomMcpServer,
    DEFAULT_APP_ZOOM, DEFAULT_CHROME_CONTRAST, DEFAULT_SEMANTIC_ESCAPE_CHARS, EditorKeymap,
    LayoutMode, MAX_APP_ZOOM, MAX_CHROME_CONTRAST, MIN_APP_ZOOM, MIN_CHROME_CONTRAST,
    NotificationSettings, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill,
    PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape,
    PromptStyleSpec, ScrollbarVisibility, TerminalPromptSettings, UiDensity, WindowMaterial,
    default_settings_path, load_settings, save_settings,
};
pub use split_tree::{
    Direction, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneDropZone, PaneId, Rect, RemoveResult,
    SplitAxis, SplitId, SplitNode,
};
pub use terminal::{
    RenderCell, RenderCursor, RenderRow, SearchMatch, SearchOptions, TerminalEngine,
    TerminalLinkTarget, TerminalNotification, TerminalSnapshot, TerminalSpawnConfig,
    ensure_zsh_integration_dir, extract_terminal_link_at_col, extract_terminal_link_span_at_col,
    format_native_prompt_env, native_prompt_env_path, now_unix_ms, should_report_output_activity,
    write_native_prompt_env,
};
pub use updater::{
    CURRENT_VERSION, GITHUB_REPO, ReleaseInfo, check_for_update, download_and_install_update,
    is_newer_version, parse_release_json, parse_semver, schedule_relaunch,
};
pub use workspace::{
    PaneInfo, PaneKind, SpaceGitContext, TabId, TerminalTab, WorkspaceState, default_session_path,
    detect_git_context, load_session, save_session,
};
