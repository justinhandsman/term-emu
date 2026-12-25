pub mod activity;
pub mod agent;
pub mod agent_surface;
pub mod app_bridge;
pub mod checkout;
pub mod checkpoints;
pub mod code_search;
pub mod data_grid;
pub mod diagnostics;
pub mod emu_extensions;
pub mod file_viewer;
pub mod files;
pub mod git_ops;
pub mod git_scm;
pub mod github_pr;
pub mod history;
pub mod input;
pub mod layouts;
pub mod mcp_skills;
pub mod osc;
pub mod persistence;
pub mod pi_runtime;
pub mod prompt_render;
pub mod security;
pub mod selection;
pub mod split_tree;
pub mod terminal;
pub mod visuals;
pub mod workspace;

pub use activity::{
    ActivityState, ActivityTracker, AttentionEvent, DEFAULT_IDLE_TIMEOUT_MS, now_unix_ms,
};
pub use agent::{
    AgentBackend, AgentConfigDiscovery, AgentConfigKind, AgentConfigScope, AgentEffort,
    AgentImageAttachment, AgentMode, AgentPermissionOption, AgentPermissionPrompt, AgentRunStatus,
    AgentRunner, AgentStreamEvent, AgentSubagentSummary, AgentTokenUsage, AgentTranscriptState,
    AgentWorkerKind, AgentWorkerStep, DEFAULT_CONTEXT_WINDOW, DetectedAgent, DetectedAgentCommand,
    DiscoveredAgentConfig, EffectiveAgentTransport, EmuExtensionStatus, MAX_IMAGE_ATTACHMENT_BYTES,
    PlanStep, PlanStepStatus, ToolCallMetadata, ToolCallStatus, ToolCategory, ToolInlineDiff,
    TranscriptItem, apply_stream_event, build_inline_diff, classify_tool_category,
    default_installed_backend, detect_available_backends, detect_available_backends_with_config,
    discover_agent_configs, discover_agent_configs_with_home, encode_attachment_for_rpc,
    encode_base64, fun_agent_session_name, is_supported_image_path, mime_type_for_image_path,
    parse_agent_jsonl_line, parse_agent_shell_command, parse_raw_agent_command,
    prepare_image_attachment_from_path, resolve_acp_command, resolve_agent_binary,
    resolve_agent_binary_with_config, resolve_default_backend, resolve_effective_transport,
    save_pasted_screenshot_bytes, tokenize_cli_flags,
};
pub use agent_surface::*;
pub use app_bridge::{
    AppBridgeCommand, AppBridgeStateSnapshot, BridgePaneSummary, BridgeSpaceSummary, CtlAction,
    MAX_APP_BRIDGE_BODY_BYTES, TERMEMU_BRIDGE_TOKEN, TERMEMU_BRIDGE_URL, TERMEMU_CLI_PATH,
    TERMEMU_SKILL_MARKDOWN, TermEmuAppBridge, constant_time_eq, ctl_help_text,
    default_termemu_skill_dirs, execute_app_bridge_http_request, handle_app_bridge_request,
    parse_ctl_args, run_app_bridge_ctl_cli, sync_termemu_agent_skills,
    sync_termemu_agent_skills_to_dirs,
};
pub use checkpoints::{
    CheckpointDiffSummary, TurnCheckpoint, capture_turn_checkpoint, restore_turn_checkpoint,
    summarize_since_checkpoint,
};
pub use code_search::{
    ProjectSearchMatch, SearchOptions, SyntaxKind, SyntaxSpan, fuzzy_score_path,
    index_project_files, search_project_files, tokenize_code_line,
};
pub use data_grid::*;
pub use diagnostics::{
    ProcessResourceSample, WorkspaceDiagnostics, build_ssh_remote_command,
    collect_workspace_diagnostics, parse_ps_output,
};
pub use emu_extensions::{
    EMU_EXTENSIONS, EMU_EXTENSIONS_DIR_ENV, EmuExtensionSpec, emu_extension_spec,
    emu_extensions_need_ui, enabled_emu_extension_paths, enabled_emu_extension_paths_for_runtime,
    is_emu_extension_enabled, is_omp_only_extension_path, resolve_emu_extensions_dir,
};
pub use file_viewer::*;
pub use files::{
    FileEntry, FilePreview, language_for_extension, list_directory, read_file_preview,
};
pub use git_ops::{
    DiffFile, DiffFileStatus, DiffLine, DiffLineKind, GitDiffSnapshot, GitWorktreeInfo,
    collect_git_diff, create_git_worktree, list_worktrees, parse_unified_diff, remove_git_worktree,
};
pub use git_scm::{
    GitScmStatus, ScmFileEntry, collect_scm_status, git_commit, git_discard_file, git_pull,
    git_push, git_stage_all, git_stage_file, git_unstage_all, git_unstage_file,
    suggest_commit_message,
};
pub use github_pr::*;
pub use history::{
    SessionBucket, SessionHistoryEntry, auto_title_from_items, classify_session_bucket,
    delete_session_history, history_dir, list_session_history, list_session_history_summaries,
    load_session_history, save_session_history, toggle_pin_session, upsert_session_history,
};
pub use input::{
    KeyInput, KeyModifiers, MouseAction, MouseButton, encode_key, encode_mouse, encode_paste,
    should_report_mouse,
};
pub use layouts::*;
pub use mcp_skills::{
    ConfigScope, McpServerEntry, McpTransport, SkillEntry, discover_mcp_servers, discover_skills,
};
pub use osc::{OscEvent, OscScanner, SessionKind, classify_session};
pub use persistence::{
    APP_ZOOM_STEP, AccentPreset, AgentHarnessSettings, AgentProtocolMode, AppSettings,
    AppearanceMode, BellBehavior, CloseOnExit, ColorAdjustments, ContrastLevel,
    CursorStyleSetting, DEFAULT_APP_ZOOM, DEFAULT_CHROME_CONTRAST, DEFAULT_SEMANTIC_ESCAPE_CHARS,
    MAX_APP_ZOOM, MAX_CHROME_CONTRAST, MIN_APP_ZOOM, MIN_CHROME_CONTRAST, PersistedSession,
    PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill, PromptFrame,
    PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape, PromptStyleSpec,
    ScrollbarVisibility, TerminalPromptSettings, ThinkingVisibility, UiDensity, WindowMaterial,
    default_session_path, load_session, save_session,
};
pub use pi_runtime::{
    ContextBreakdown, ContextSlice, DEFAULT_EMU_SYSTEM_PROMPT, EMU_TOOL_PROMPT_DEFAULTS,
    EmuToolPromptSpec, PI_MODEL_CATALOG, PI_PROVIDER_SETUP_SPECS, PiAppearanceSettings,
    PiAvailableModel, PiCompactionMethodEntry, PiCompactionSettings, PiCompactionStatus,
    PiContextSettings, PiCustomProviderEntry, PiDoubleEscapeAction, PiExtensionUiMethod,
    PiExtensionUiRequest, PiFilesSettings, PiInteractionSettings, PiLiveModelCatalog,
    PiMemorySettings, PiModelCatalogEntry, PiModelSettings, PiProviderAuthSource, PiProviderKind,
    PiProviderSetupSpec, PiProviderStatusSnapshot, PiProviderSummary, PiProvidersSettings,
    PiQueueKind, PiQueueMode, PiQueuedMessage, PiQuietStartup, PiResourceDiscovery,
    PiRetrySettings, PiRetryStatus, PiSettings, PiSettingsCategory, PiShellSettings,
    PiTasksSettings, PiThinkingLevel, PiToolsSettings, PiTransport, TERMEMU_EMU_PROMPTS_FILE_ENV,
    TERMEMU_EMU_SETTINGS_FILE_ENV, UsageAnalyticsReport, UsageProviderQuota,
    compute_context_breakdown, compute_effective_pi_compaction_override, compute_usage_report,
    default_emu_tool_prompt,
    discover_pi_available_models, discover_pi_available_models_with_settings,
    discover_pi_resources, discover_pi_resources_with_home, fallback_pi_available_models,
    find_emu_tool_prompt_spec, find_pi_model_catalog_entry, format_pi_abort_bash_command,
    format_pi_bash_command, format_pi_compact_command, format_pi_extension_ui_response,
    format_pi_follow_up_command, format_pi_follow_up_command_with_images, format_pi_prompt_command,
    format_pi_prompt_command_with_images, format_pi_set_auto_compaction_command,
    format_pi_set_auto_retry_command, format_pi_set_follow_up_mode_command,
    format_pi_set_model_command, format_pi_set_steering_mode_command, format_pi_steer_command,
    format_pi_steer_command_with_images, format_pi_steer_subagent_command,
    format_pi_streaming_prompt_command_with_images, format_pi_subagent_subscription_command,
    format_pi_thinking_level_command, format_pi_turn_compact_command,
    format_pi_turn_prompt_command_with_images,
    global_emu_prompts_path, global_emu_prompts_path_with_home, global_emu_settings_path,
    global_emu_settings_path_with_home, global_omp_config_path, global_pi_auth_path,
    global_pi_models_path, global_pi_settings_path, inspect_pi_providers_status,
    inspect_pi_providers_status_with_home, is_omp_binary, is_pi_provider_authenticated,
    is_pi_provider_authenticated_with_home, is_pi_provider_authenticated_with_home_and_settings,
    is_pi_provider_authenticated_with_settings, list_pi_custom_providers,
    list_pi_custom_providers_with_home, load_runtime_settings_from_disk,
    load_runtime_settings_from_disk_with_config, mask_pi_secret_hint, merge_omp_config_yml_into,
    parse_bang_bash_command, parse_omp_model_roles_yaml, parse_pi_available_models_rpc_response,
    parse_pi_rpc_line, parse_slash_compact_command, pi_provider_display_name, project_omp_config_path, project_pi_settings_path,
    read_emu_prompts_overlay_into, read_omp_config_yml, read_pi_settings_json,
    record_live_pi_model_window, record_live_pi_model_windows,
    remove_pi_auth_credential, remove_pi_auth_credential_with_home, remove_pi_custom_provider,
    remove_pi_custom_provider_with_home, render_emu_prompts_overlay_json,
    render_emu_settings_overlay_json, render_omp_config_overlay_yml, save_pi_auth_api_key,
    save_pi_auth_api_key_with_home, save_pi_provider_base_url, save_pi_provider_base_url_with_home,
    snapshot_live_pi_model_windows, summarize_pi_providers, sync_runtime_settings_to_disk,
    sync_runtime_settings_to_disk_with_config, upsert_pi_custom_provider,
    upsert_pi_custom_provider_with_home, write_emu_prompts_overlay, write_emu_prompts_overlay_to,
    write_emu_settings_overlay, write_emu_settings_overlay_to, write_omp_config_yml,
    write_omp_overlay_config, write_pi_settings_json, write_pi_settings_json_with_models,
};
pub use prompt_render::{
    PromptRenderContext, collect_prompt_render_context, format_clock_hms, format_duration_compact,
    format_prompt_directory, format_prompt_git, native_prompt_config_path,
    parse_git_porcelain_summary, read_native_prompt_config, render_ansi_prompt,
    run_render_prompt_cli, should_use_native_prompt, write_native_prompt_config,
};
pub use security::redact_secrets;
pub use selection::{auto_scroll_delta, pixel_to_grid_point};
pub use split_tree::{
    Direction, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneDropZone, PaneId, Rect, RemoveResult,
    SplitAxis, SplitId, SplitNode,
};
pub use terminal::{
    RenderCell, RenderCursor, RenderRow, SearchMatch, TerminalBlockSnapshot, TerminalBlockSummary,
    TerminalCompletion, TerminalCompletionKind, TerminalEngine, TerminalNotification,
    TerminalRuntimeOptions, TerminalSnapshot, TerminalSpawnConfig, ensure_zsh_integration_dir,
    filter_block_output, format_block_duration, format_block_for_copy, format_native_prompt_env,
    native_prompt_env_path, suggest_terminal_completions, write_native_prompt_env,
};
pub use visuals::{
    ChartKind, ChartSeriesPoint, MermaidEdge, MermaidGraph, MermaidNode, TerminalLinkTarget,
    VisualChartSpec, extract_terminal_link_at_col, parse_chart_spec, parse_mermaid_diagram,
};
pub use workspace::{
    FilteredSpace, PaneDescriptor, Space, SpaceGitContext, SpaceId, Tab, TabId, WorkspaceModel,
    detect_git_context,
};
