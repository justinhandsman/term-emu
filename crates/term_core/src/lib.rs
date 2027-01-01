pub mod agent;
pub mod agent_backends;
pub mod automations;
pub mod browser_ipc;
pub mod checkpoints;
pub mod daemon;
pub mod daemon_protocol;
pub mod files;
pub mod git;
pub mod git_service;
pub mod input;
pub mod layerfs;
pub mod mcp_marketplace;
pub mod memory;
pub mod notifications;
pub mod omp_config;
pub mod omp_providers;
pub mod omp_usage;
pub mod osc;
pub mod prompt_render;
pub mod provider_settings;
pub mod pty_poller;
pub mod rich_content;
pub mod sandbox;
pub mod scrollback_archive;
pub mod secrets;
pub mod selection;
pub mod settings;
pub mod skills_marketplace;
pub mod split_tree;
pub mod terminal;
pub mod updater;
pub mod workspace;
pub mod workspace_ipc;

pub use agent::{
    AgentCheckpointHandle, AgentCompactionStatus, AgentConfigChoice, AgentConfigOption,
    AgentElicitationField,
    AgentElicitationFieldKind, AgentElicitationOption, AgentElicitationPrompt,
    AgentImageAttachment, AgentInlineDiff, AgentIrcDirection, AgentKind,
    AgentPendingAlert, AgentPermissionOption, AgentPermissionPrompt, AgentPlanDraft,
    AgentPlanEntry, AgentPlanReviewMeta, AgentQueuedMessage, AgentRetryStatus, AgentRunStatus,
    AgentSession, AgentShellLaunch, AgentSlashCommand, AgentSubagentWorker, AgentToolCall,
    AgentToolCategory, AgentToolStatus, AgentTranscriptItem, AgentTranscriptState,
    AgentUsageMetrics, ContextBreakdown, ContextSlice, ContextSliceRole,
    MAX_IMAGE_ATTACHMENT_BYTES, McpConfigScope, McpServerEntry, McpTransport, OmpSessionSummary,
    ParsedIrcBlock, ParsedSkillInvocation, SubagentLiveActivity, SubagentRefreshHandle,
    WordDiffSpan, WorkerRecentTool,
    apply_acp_method,
    build_acp_prompt_blocks, build_agent_cli_command, build_agent_cli_command_with_mcp,
    build_omp_cli_command, build_omp_cli_command_with_mcp, compute_context_breakdown,
    compute_word_diff, decode_base64_bytes, default_plan_save_path,
    derive_session_title_from_prompt, detect_image_mime_type, discover_mcp_servers,
    discover_mcp_servers_with_enabled, encode_acp_mcp_servers, encode_acp_mcp_servers_filtered,
    encode_base64, extract_irc_and_task_results, extract_subagent_workers,
    image_attachment_from_bytes, is_generic_agent_title, is_plan_file_path, list_emu_sessions,
    list_omp_sessions, list_omp_sessions_in_dir, load_image_attachment_from_path,
    lookup_agent_session_title,
    parse_agent_shell_invocation, parse_mcp_config_json, parse_omp_subagent_jsonl_str,
    parse_skill_invocation_message, plan_filename_for_title, read_omp_subagent_live_activity,
    resolve_agent_binary, resolve_omp_binary, resolve_plan_disk_path,
    sanitize_user_message_for_display, save_plan_markdown, spawn_local_bash_into_state,
    summarize_omp_session_jsonl,
};
pub use automations::{
    AutomationWebhookServer, AutomationWorkflow, AutomationsStore, CRON_PRESETS, CalendarEntry,
    CalendarEntryKind, CalendarViewMode, CivilDate, CivilDateTime, ConditionRule, CronPreset,
    CronSchedule, EdgeCondition, EventSource, EventTriggerFilter, GitOperation,
    IncomingAutomationEvent, MAX_EVENT_LOG, MAX_RUN_HISTORY, RunExecutionOptions, RunMode,
    RunStatus, RunTriggerKind, ScheduleSpec, SimMockOutcome, StepRunRecord, StepRunStatus,
    TriggerSpec, ValidationIssue, ValidationSeverity, WebhookSecrets, WebhookServerConfig,
    WorkflowEdge, WorkflowNode, WorkflowNodeKind, WorkflowNotifyPayload, WorkflowRun,
    WorkflowTemplateKind, auto_layout_workflow, automations_now_ms, build_calendar_entries,
    build_omp_argv, create_workflow_from_template, default_automations_path, describe_cron_human,
    execute_workflow_run, format_duration_compact, hmac_sha256_hex, load_automations_store,
    local_tz_offset_secs, matches_event_trigger, parse_incoming_event, parse_rfc822_tz_offset,
    post_event_to_local_webhook, render_template, sample_event_for_source, sample_webhook_payload,
    save_automations_store, schedule_due_minute, seed_starter_store, sha256,
    slack_url_verification_challenge, starter_workflows, topological_order, truncate_one_line,
    validate_workflow, verify_webhook_signature, would_create_cycle,
};
pub use browser_ipc::{
    BROWSER_MCP_SERVER_NAME, BrowserCommand, BrowserIpcGuard, BrowserIpcRequest,
    BrowserPaneSummary, BrowserPlacement, BrowserResponse, DEFAULT_BROWSER_URL,
    build_builtin_browser_mcp_server, build_builtin_browser_mcp_server_for_pane,
    default_browser_socket_path, display_label_for_url, normalize_browser_url,
    run_browser_mcp_stdio, run_browser_mcp_stdio_with_caller, send_browser_command,
    send_browser_command_with_caller, start_browser_ipc_server,
};
pub use files::{
    FileEntry, FileViewerContent, GitDiffLine, GitDiffLineKind, GitFileDiff, GitFileStatus,
    IncrementalPathFilter, PathIndex, collect_git_modified_paths,
    collect_git_modified_paths_cached, collect_git_working_diffs, language_for_extension,
    list_directory, load_directory_for_viewer, load_file_for_viewer, parse_unified_git_diff,
};
pub use input::{
    KeyInput, KeyModifiers, MouseAction, MouseButton, encode_key, encode_mouse, encode_paste,
    should_report_mouse,
};
pub use layerfs::{
    EPHEMERAL_SANDBOX_INSTALL_CMD, IsolationInfraStatus, LAYERFS_CALLER, LAYERFS_INSTALL_CMD,
    LayerFsFileChange, LayerFsWorkspaceInfo, build_isolation_mcp_servers, detect_isolation_infra,
    ensure_ephemeral_sandbox_gateway, ensure_layerfs_home_ready,
    invalidate_isolation_infra_cache, isolation_env_vars,
    layerfs_branch_publish, layerfs_mount_isolated_workspace, layerfs_publish_and_export,
    layerfs_workspace_cleanup, layerfs_workspace_commit, layerfs_workspace_status,
    layerfs_workspace_unmount, sanitize_layerfs_ident,
};
pub use mcp_marketplace::{
    InstalledMcpServer, MCP_REGISTRY_API_BASE_URL, McpCategory, McpConfigField,
    McpConfigFieldKind, McpInstallOutcome, McpMarketplaceEntry, McpRegistryPage,
    McpTransportOption, OmpMcpScope, build_omp_mcp_server_json, default_mcp_registry_cache_path,
    derive_mcp_server_key, featured_mcp_servers, fetch_mcp_registry_page,
    format_mcp_config_preview, infer_mcp_category, install_mcp_server_to_file,
    install_mcp_server_to_omp, load_cached_mcp_registry, omp_global_mcp_config_path,
    omp_project_mcp_config_path, parse_mcp_registry_json, scan_installed_mcp_in_files,
    scan_installed_omp_mcp_servers, search_mcp_registry, target_mcp_config_path,
    uninstall_mcp_server_from_file,
};
pub use memory::{
    MEMORY_MCP_SERVER_NAME, MemoryDocument, MemoryDocumentKind, WorkspaceMemorySet,
    append_memory_note_in_dir, append_shared_memory_note, build_builtin_memory_mcp_server,
    build_shared_memory_prompt_block, build_shared_memory_prompt_from_set, delete_memory_document,
    encode_omp_workspace_slug, list_omp_memory_workspaces, load_memories_from_dir,
    load_workspace_memories, memory_mcp_tools_manifest, resolve_global_memory_path,
    resolve_omp_memories_root, resolve_workspace_memory_dir, run_memory_mcp_stdio,
    write_memory_document, write_memory_file_at,
};
pub use notifications::{
    AgentHookKind, AgentHookStatus, AgentNotification, DEFAULT_TOAST_DURATION_MS,
    IncomingHookPayload, IncomingSocketMessage, MAX_NOTIFICATIONS, NOTIFICATION_SOUNDS,
    NotificationCenter, NotificationFilter, NotificationId, NotificationKind, NotificationOrigin,
    NotifySocketGuard, ShellCommand, classify_notification_kind, default_notify_socket_path,
    deliver_os_notification, detect_all_agent_hooks, format_relative_time, install_agent_hook,
    normalize_agent_label, parse_agent_hook_payload, play_notification_sound,
    resolve_notify_binary_path, send_hook_notification, send_shell_command, start_ipc_listener,
    start_notify_listener, truncate_chars, uninstall_agent_hook,
};
pub use omp_config::{
    OmpConfigEntry, OmpLiveConfig, OmpThemeFile, OmpThemeSelection, OmpValueType,
    discover_omp_theme_files, discover_omp_theme_files_in_dir, load_omp_live_config,
    parse_omp_config_list_json, parse_omp_config_list_json_with_overrides,
    parse_omp_enum_valid_values, parse_omp_theme_selection_yaml, probe_omp_enum_options,
    read_omp_theme_selection, reset_omp_config_value, set_omp_config_value,
};
pub use omp_providers::{
    OMP_PROVIDERS, OmpProviderAuthKind, OmpProviderCategory, OmpProviderConnectionState,
    OmpProviderSnapshot, OmpProviderSpec, detect_provider_snapshot, parse_models_providers,
    parse_usage_connected_providers,
};
pub use omp_usage::{
    DailyUsageBucket, ModelUsageSummary, OmpUsageDataset, OmpUsageEvent, OmpUsageRange,
    OmpUsageReport, ProjectUsageSummary, SpendSeriesEntry, TokenKind, UsageTotals,
    build_usage_report, civil_from_days, current_local_day_epoch, days_from_civil,
    format_compact_tokens, format_usd, load_omp_usage_dataset, load_omp_usage_dataset_from_dir,
    load_omp_usage_dataset_with_clock, month_short, nice_cost_axis_ceiling,
    nice_token_axis_ceiling, parse_iso8601_unix_secs, parse_timestamp_to_local_day,
    resolve_omp_agent_dir, resolve_omp_sessions_dir, weekday_short,
};
pub use osc::{OscEvent, OscScanner, OscUrgency, SessionKind, classify_session, detect_agent_name};
pub use prompt_render::{
    PromptRenderContext, PromptSchemePalette, PromptThemeAccents, collect_prompt_render_context,
    generate_zero_fork_zsh_prompt_script, generate_zero_fork_zsh_prompt_script_with_theme,
    native_prompt_config_path, native_prompt_zsh_script_path, prompt_scheme_palette,
    read_native_prompt_config, render_ansi_prompt, render_ansi_prompt_with_theme,
    run_render_prompt_cli, should_use_native_prompt, write_native_prompt_config,
    write_zero_fork_zsh_prompt_script, write_zero_fork_zsh_prompt_script_with_theme,
};
pub use pty_poller::{
    IdlePtyPoller, PTY_BATCH_BUDGET, PTY_BATCH_BYTES, PTY_READER_IDLE, PTY_SATURATED_BYTES,
    PtyBatchReader, REFILL_RETRIES, drain_pty_nonblocking,
};
pub use rich_content::{
    AutolinkContext, ChartBlock, ChartKind, ChartSankeyLink, ChartSankeyNode, ChartSeries,
    ChartSpec, CodeBlockSpec, DiagramBlock, DiagramDirection, DiagramEdge, DiagramEdgeStyle,
    DiagramGroup, DiagramKind, DiagramNode, DiagramNodeShape, DiagramSpec, FlowchartLayout,
    LayoutEdge, LayoutGroup, LayoutNode, RichMarkdownSegment, ScriptRunner, SequenceLayout,
    SequenceLayoutColumn, SequenceLayoutMessage, SequenceMessage, SequenceNote,
    SequenceParticipant, autolink_agent_markdown, discover_autolink_context, display_language_name,
    extract_chart_from_output, format_compact_number, language_file_extension, layout_flowchart,
    layout_sequence, normalize_code_language, parse_chart_spec, parse_diagram_spec,
    parse_rich_markdown, parse_rich_markdown_streaming, settle_streaming_reveal_cut,
    split_streaming_markdown_chunks,
};
pub use scrollback_archive::{
    ArchivedCell, ArchivedRow, DEFAULT_MAX_ARCHIVED_LINES, OPEN_PAGES, PAGE_LINES,
    ScrollbackArchive,
};
pub use sandbox::{
    AgentSandboxPolicy, MACOS_SANDBOX_EXEC_PATH, build_emu_launch_command,
    build_macos_seatbelt_profile, build_omp_config_overlay_yaml, build_omp_launch_command,
    is_os_sandbox_supported, resolve_git_worktree_dirs,
};
pub use secrets::{
    AGENT_API_KEY_ENV_VARS, AgentApiKeyStatus, SecretCategory, SecretEntry, SecretsVault,
    VaultKeySource, agent_api_key_status, clear_agent_api_key, collect_agent_env_vars,
    collect_agent_env_vars_from_vault, decrypt_vault_json, default_vault_path, encrypt_vault_json,
    generate_strong_password, invalidate_agent_env_cache, load_secrets_vault,
    remove_agent_api_key_in_vault, resolve_master_key, save_agent_api_key, save_secrets_vault,
    upsert_agent_api_key_in_vault,
};
pub use selection::{auto_scroll_delta, pixel_to_grid_point};
pub use skills_marketplace::{
    InstalledSkill, InstalledSkillLocation, OmpSkillScope, SKILLS_SH_BASE_URL, SkillCatalogPage,
    SkillDetail, SkillEntry, SkillInstallOutcome, SkillSearchResult, agents_global_skills_dir,
    agents_project_skills_dir, default_skills_catalog_cache_path, fetch_skill_detail,
    fetch_skills_catalog, find_matching_skill_dir, format_install_count,
    install_from_local_skill_dir, install_skill_to_dir, install_skill_to_omp,
    load_cached_skills_catalog, omp_global_skills_dir, omp_project_skills_dir,
    parse_catalog_page_json,
    parse_github_owner_repo, parse_search_result_json, parse_skill_frontmatter,
    sanitize_skill_dir_name, scan_installed_omp_skills, scan_installed_omp_skills_in_roots,
    search_skills_sh, target_skills_root, uninstall_skill_from_omp,
    uninstall_skill_in_allowed_roots, url_encode_query,
};
pub use settings::{
    AccentPreset, AgentBackdropStyle, AgentChatStyle, AgentComposerLayout, AgentComposerShape,
    AgentContextBarStyle, AgentDensity, AgentDiffViewStyle, AgentFontStyle, AgentHeroStyle,
    AgentInterfaceMode, AgentIsolationMode, AgentOpenPlacement, AgentPermissionMode,
    AgentSandboxMode, AgentStatusBarStyle, AgentSubagentDockStyle, AgentThinkingStyle,
    AgentToolDisplay, AgentToolVisualStyle, AgentTranscriptWidth, AgentUserBubbleStyle,
    AppSettings, AppearanceMode, BackgroundFit, BackgroundImageSettings,
    BellBehavior, CloseOnExit, ColorAdjustments, CursorStyleSetting, CustomMcpServer,
    DEFAULT_APP_ZOOM, DEFAULT_CHROME_CONTRAST, DEFAULT_RAIL_WIDTH, DEFAULT_SEMANTIC_ESCAPE_CHARS,
    EditorKeymap, LayoutMode, MAX_AGENT_FONT_SIZE, MAX_APP_ZOOM, MAX_CHROME_CONTRAST,
    MAX_RAIL_WIDTH, MIN_AGENT_FONT_SIZE, MIN_APP_ZOOM, MIN_CHROME_CONTRAST, MIN_RAIL_WIDTH,
    NotificationSettings, PointerShape, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle,
    PromptFill, PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator,
    PromptShape, PromptStyleSpec, RailSide, ScrollbarVisibility, TerminalPromptSettings, UiDensity,
    WindowMaterial,
    default_settings_path, load_settings, save_settings,
};
pub use provider_settings::{
    ProviderEffectiveSettings, ProviderSettingMapping, ProviderSupportLevel,
    all_provider_settings_mappings, map_provider_settings, normalize_permission_for_provider,
    normalize_sandbox_for_provider, normalize_thinking_for_provider,
};
pub use split_tree::{
    Direction, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneDropZone, PaneId, Rect, RemoveResult,
    SplitAxis, SplitId, SplitNode,
};
pub use terminal::{
    RenderCell, RenderCursor, RenderRow, SearchMatch, SearchOptions, TerminalEngine,
    TerminalLinkTarget, TerminalNotification, TerminalQueryPalette, TerminalSnapshot,
    TerminalSpawnConfig, ensure_zsh_integration_dir, extract_terminal_link_at_col,
    extract_terminal_link_span_at_col, format_native_prompt_env, native_prompt_env_path,
    now_unix_ms, resolve_query_palette_rgb, should_report_output_activity, write_native_prompt_env,
};
pub use updater::{
    CURRENT_VERSION, GITHUB_REPO, ReleaseInfo, cargo_semver_string, check_for_update,
    download_and_install_update, increment_version, is_newer_version, parse_release_json,
    parse_semver, schedule_relaunch,
};
pub use workspace::{
    PaneInfo, PaneKind, SpaceGitContext, TabId, TerminalTab, WorkspaceState, default_session_path,
    detect_git_context, load_session, save_session,
};
pub use checkpoints::{
    CheckpointFileSnapshot, FileEditReview, MAX_CHECKPOINT_CHARS, MAX_CHECKPOINTS,
    MAX_DISCARD_BACKUPS, ReviewHunk, SessionCheckpointStore, TurnCheckpoint,
    build_unified_patch_for_texts, compute_review_hunks, keep_review_hunk, reject_review_hunk,
    split_review_lines,
};
pub use git::{
    GitBranchInfo, GitChangeEntry, GitChangeGroup, GitCommitSummary, GitDiffScope,
    GitRepoSnapshot, GitStashEntry, GitWorktreeInfo, UnifiedPatchHunk, build_ai_commit_prompt,
    build_single_hunk_patch, extract_patch_hunks, git_add_worktree, git_checkout_branch,
    git_commit, git_create_branch, git_delete_branch, git_dirty_count_fast, git_discard_hunk,
    git_discard_path, git_fetch, git_list_branches, git_list_commits, git_list_stashes,
    git_list_worktrees, git_prune_worktrees, git_pull, git_push, git_remove_worktree,
    git_repo_root, git_stage_all, git_stage_hunk, git_stage_paths, git_stash_pop, git_stash_push,
    git_status_snapshot, git_status_snapshot_with_options, git_unified_patch, git_unstage_all,
    git_unstage_hunk, git_unstage_paths,
};
pub use git_service::{
    BASE_POLL as GIT_SERVICE_BASE_POLL, GitServiceSnapshot, GitServiceStats, GitStatusService,
    KEEP as GIT_SERVICE_KEEP, POLL_SHARE as GIT_SERVICE_POLL_SHARE,
    WATCH_DEBOUNCE as GIT_SERVICE_WATCH_DEBOUNCE, global_git_service, is_git_state_path,
    poll_interval_for,
};
pub use daemon_protocol::{
    CHEAP_REPLAY_BYTES, DaemonPaneMeta, DaemonRequest, DaemonResponse, HibernationSnapshot,
    MAX_FRAME_BYTES, REPLAY_CAP_BYTES, ReplayRing, read_frame, read_hibernation_history_page,
    read_hibernation_snapshot, try_read_frame, write_frame, write_hibernation_snapshot,
};
pub use daemon::{
    DaemonClient, SessionDaemonConfig, SessionDaemonServer, SessionDaemonState,
    default_daemon_socket_path, default_hibernation_dir, ensure_daemon_running,
    format_macos_launch_agent_plist, macos_launch_agent_path, run_session_daemon,
};
pub use emu_protocol::termemu_ipc::{
    BrowserBatchStep, BrowserConsoleEntry, BrowserScreenshotResult, ExtendedAppCommand,
};
pub use workspace_ipc::{
    CreateTabSpec, WORKSPACE_MCP_SERVER_NAME, WorkspaceCommand, WorkspaceIpcGuard,
    WorkspaceIpcRequest, WorkspaceResponse, WorkspaceWireCommand,
    build_builtin_workspace_mcp_server, default_workspace_socket_path,
    parse_workspace_mcp_tool_call, run_workspace_mcp_stdio, send_extended_workspace_command,
    send_workspace_command, start_workspace_ipc_server, workspace_mcp_tools_manifest,
};
