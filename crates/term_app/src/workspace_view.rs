use crate::{AppBridgeGlobal, ToggleWhiteboard};
use crate::actions::*;
use crate::agent_view::{AgentView, AgentViewEvent};
use crate::api_client_view::{ApiClientView, ApiClientViewEvent};
use crate::automations_view::{AutomationsView, AutomationsViewEvent};
use crate::browser_view::{BrowserView, BrowserViewEvent};
use crate::code_editor_view::{CodeEditorEvent, CodeEditorView};
use crate::components::dev_hud::{DevHudState, render_dev_hud};
use crate::components::pi_settings_modal::{
    PiProviderModalAction, close_pi_settings_transient_ui, render_pi_settings_sections,
    reset_pi_settings_transient_ui,
};
use crate::components::text_input::{TextInput, TextInputEvent};
use crate::db_client_view::{DbClientView, DbClientViewEvent};
use crate::design_view::{DesignStudioView, DesignViewEvent};
use crate::diff_view::{DiffView, DiffViewEvent};
use crate::file_explorer_view::{FileExplorerEvent, FileExplorerView};
use crate::inbox_view::{InboxLiveFeed, InboxSpaceTasks, InboxView, InboxViewEvent};
use crate::kanban_view::{
    KanbanView, KanbanViewEvent, keychain_account_key, keychain_account_key_for_space,
};
use crate::markdown_editor_view::{MarkdownEditorView, MarkdownViewEvent};
use crate::scm_view::{ScmView, ScmViewEvent};
use crate::search_view::{ProjectSearchEvent, ProjectSearchView};
use crate::surface_view::{SurfaceView, SurfaceViewEvent};
use crate::terminal_session::{TerminalSession, TerminalSessionEvent};
use crate::terminal_view::{TerminalView, TerminalViewEvent};
use crate::theme::{AppThemeState, px};
use crate::views::settings_studio::SettingsCategory;
use crate::views::sidebar::DraggedSidebar;
use crate::views::{activity_rail, overlays, sidebar, split_pane, titlebar};
use crate::whiteboard_view::{WhiteboardView, WhiteboardViewEvent};
use crate::worktree_view::WorktreeViewEvent;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{Status as _, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Bounds, Context, CursorStyle, DragMoveEvent, Empty, Entity, EntityId,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use term_core::history::Uuid;
use term_core::{
    APP_ZOOM_STEP, ActivityState, ActivityTracker, AgentBackend, AgentConfigDiscovery, AgentEffort,
    AgentHarnessSettings, AppBridgeCommand, AppSettings, BellBehavior, BridgeDesignSummary,
    BridgePaneSummary, BridgeSpaceSummary, BrowserBookmark, BrowserControlBridge, BuiltinExtension,
    CloseOnExit, Direction, ExtensionRegistry, InboxAgentSnapshot, InboxItem,
    InboxNotificationEntry, IssueSyncProvider, KanbanTask, LayoutNodeTemplate, LayoutPaneTemplate,
    MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, McpServerEntry, PaneDescriptor, PaneDropZone, PaneId,
    PersistedSession, PiResourceDiscovery, PiSettings, PiSettingsCategory, PiThinkingLevel,
    QuickTask, Rect, SavedWorkspaceLayout, SessionKind, SkillEntry, Space, SpaceId, SplitAxis,
    SplitId, SplitNode, Tab, TabId, TaskColumn, TaskId, TermEmuAppBridge, TerminalPromptSettings,
    TerminalRuntimeOptions, TerminalSpawnConfig, TmuxSessionInfo, Vec2, WhiteboardTemplate,
    WorkspaceDiagnostics, WorkspaceModel, build_ssh_remote_command,
    build_tmux_attach_command, builtin_workspace_layouts, capture_layout_from_split_tree,
    collect_scm_status, collect_workspace_diagnostics, compile_mermaid_to_whiteboard,
    create_git_worktree, create_whiteboard_file, default_bookmarks_path,
    default_session_path, discover_agent_configs, discover_mcp_servers, discover_pi_resources,
    discover_quick_tasks, discover_skills, extract_mermaid_block, fetch_jira_issues,
    fetch_linear_sync_bundle, find_task_index_by_query, fun_agent_session_name, fuzzy_score_path,
    global_omp_config_path,
    global_pi_settings_path, inbox_items_from_agents, inbox_items_from_kanban,
    inbox_items_from_notifications, inbox_items_from_task_subtasks, index_project_files,
    keychain_get_secret, list_designs, list_notes, list_whiteboards, load_browser_bookmarks,
    load_saved_layouts, load_whiteboard, local_task_inbox_items,
    merge_synced_tasks, normalize_bookmark_url, notes_root, now_unix_ms, probe_tmux_sessions,
    push_jira_issue_column, push_linear_issue_column, resolve_default_backend,
    save_browser_bookmarks, save_custom_layouts, save_session, save_whiteboard,
    scaffold_sample_extension, sync_termemu_agent_skills,
};

mod design_bridge;

/// Tier 1 Full-Canvas Primary Views that replace the main workspace canvas cleanly
/// while keeping all live Terminal/Agent tabs untouched underneath.
/// Every app pinned to the left Activity Rail — built-in or user-added — opens here full-pane.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrimaryViewKind {
    Inbox,
    Notes,
    Automations,
    Kanban,
    DesignStudio,
    Whiteboard,
    ApiClient,
    DbClient,
    Agent,
    Browser,
    CodeEditor,
    Files,
    SourceControl,
    ProjectSearch,
    Diff,
    External(String),
}

impl PrimaryViewKind {
    /// Maps default Tier-1 primary view extension IDs (used by non-rail `activate_extension`).
    pub fn from_extension_id(id: &str) -> Option<Self> {
        match id {
            "builtin.inbox" => Some(Self::Inbox),
            "builtin.markdown" => Some(Self::Notes),
            "builtin.automations" => Some(Self::Automations),
            "builtin.kanban" => Some(Self::Kanban),
            "builtin.designs" => Some(Self::DesignStudio),
            "builtin.whiteboard" => Some(Self::Whiteboard),
            "builtin.api-client" => Some(Self::ApiClient),
            "builtin.db-client" => Some(Self::DbClient),
            _ => None,
        }
    }

    /// Maps ANY sidebar Activity Rail app (built-in Primary Views, pinned Workspace Apps /
    /// Inspectors, or user-added external extensions) to its full-pane `PrimaryViewKind`.
    pub fn from_rail_extension_id(id: &str) -> Self {
        match id {
            "builtin.inbox" => Self::Inbox,
            "builtin.markdown" => Self::Notes,
            "builtin.automations" => Self::Automations,
            "builtin.kanban" => Self::Kanban,
            "builtin.designs" => Self::DesignStudio,
            "builtin.whiteboard" => Self::Whiteboard,
            "builtin.api-client" => Self::ApiClient,
            "builtin.db-client" => Self::DbClient,
            "builtin.agent" => Self::Agent,
            "builtin.browser" => Self::Browser,
            "builtin.editor" => Self::CodeEditor,
            "builtin.files" => Self::Files,
            "builtin.scm" | "builtin.worktrees" => Self::SourceControl,
            "builtin.search" => Self::ProjectSearch,
            "builtin.diff" => Self::Diff,
            other => Self::External(other.to_string()),
        }
    }

    pub fn extension_id(&self) -> &str {
        match self {
            Self::Inbox => "builtin.inbox",
            Self::Notes => "builtin.markdown",
            Self::Automations => "builtin.automations",
            Self::Kanban => "builtin.kanban",
            Self::DesignStudio => "builtin.designs",
            Self::Whiteboard => "builtin.whiteboard",
            Self::ApiClient => "builtin.api-client",
            Self::DbClient => "builtin.db-client",
            Self::Agent => "builtin.agent",
            Self::Browser => "builtin.browser",
            Self::CodeEditor => "builtin.editor",
            Self::Files => "builtin.files",
            Self::SourceControl => "builtin.scm",
            Self::ProjectSearch => "builtin.search",
            Self::Diff => "builtin.diff",
            Self::External(id) => id.as_str(),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Inbox => "Inbox",
            Self::Notes => "Notes",
            Self::Automations => "Automations",
            Self::Kanban => "Kanban",
            Self::DesignStudio => "Design Studio",
            Self::Whiteboard => "Whiteboard",
            Self::ApiClient => "API Client",
            Self::DbClient => "DB Client",
            Self::Agent => "Emu Agent",
            Self::Browser => "Browser",
            Self::CodeEditor => "Code Editor",
            Self::Files => "Files",
            Self::SourceControl => "Git",
            Self::ProjectSearch => "Search",
            Self::Diff => "Git Diff",
            Self::External(id) => id.as_str(),
        }
    }
}

/// Tier 2 Side Inspectors that swap cleanly inside a single auto-sized right panel
/// (~35% width) instead of stacking infinitely to the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InspectorKind {
    Files,
    Scm,
    Search,
    Diff,
}

impl InspectorKind {
    pub fn from_extension_id(id: &str) -> Option<Self> {
        match id {
            "builtin.files" => Some(Self::Files),
            "builtin.scm" | "builtin.worktrees" => Some(Self::Scm),
            "builtin.search" => Some(Self::Search),
            "builtin.diff" => Some(Self::Diff),
            _ => None,
        }
    }

    pub fn from_descriptor(desc: &PaneDescriptor) -> Option<Self> {
        match desc {
            PaneDescriptor::FileExplorer { .. } => Some(Self::Files),
            PaneDescriptor::SourceControl { .. } | PaneDescriptor::Worktrees { .. } => Some(Self::Scm),
            PaneDescriptor::ProjectSearch { .. } => Some(Self::Search),
            PaneDescriptor::DiffView { .. } => Some(Self::Diff),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub enum PaneSurface {
    Terminal(Entity<TerminalView>),
    Agent(Entity<AgentView>),
    Diff(Entity<DiffView>),
    FileExplorer(Entity<FileExplorerView>),
    Kanban(Entity<KanbanView>),
    DesignStudio(Entity<DesignStudioView>),
    Whiteboard(Entity<WhiteboardView>),
    ApiClient(Entity<ApiClientView>),
    DbClient(Entity<DbClientView>),
    MarkdownEditor(Entity<MarkdownEditorView>),
    Browser(Entity<BrowserView>),
    SourceControl(Entity<ScmView>),
    CodeEditor(Entity<CodeEditorView>),
    ProjectSearch(Entity<ProjectSearchView>),
    Inbox(Entity<InboxView>),
    Automations(Entity<AutomationsView>),
    SurfaceExtension(Entity<SurfaceView>),
}

impl PaneSurface {
    pub fn render_any(&self) -> AnyElement {
        match self {
            PaneSurface::Terminal(view) => view.clone().into_any_element(),
            PaneSurface::Agent(view) => view.clone().into_any_element(),
            PaneSurface::Diff(view) => view.clone().into_any_element(),
            PaneSurface::FileExplorer(view) => view.clone().into_any_element(),
            PaneSurface::Kanban(view) => view.clone().into_any_element(),
            PaneSurface::DesignStudio(view) => view.clone().into_any_element(),
            PaneSurface::Whiteboard(view) => view.clone().into_any_element(),
            PaneSurface::ApiClient(view) => view.clone().into_any_element(),
            PaneSurface::DbClient(view) => view.clone().into_any_element(),
            PaneSurface::MarkdownEditor(view) => view.clone().into_any_element(),
            PaneSurface::Browser(view) => view.clone().into_any_element(),
            PaneSurface::SourceControl(view) => view.clone().into_any_element(),
            PaneSurface::CodeEditor(view) => view.clone().into_any_element(),
            PaneSurface::ProjectSearch(view) => view.clone().into_any_element(),
            PaneSurface::Inbox(view) => view.clone().into_any_element(),
            PaneSurface::Automations(view) => view.clone().into_any_element(),
            PaneSurface::SurfaceExtension(view) => view.clone().into_any_element(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutsModalTab {
    #[default]
    Layouts,
    QuickTasks,
    Tmux,
}

#[derive(Debug, Clone)]
pub enum OverlayKind {
    None,
    NewSpace {
        create_worktree: bool,
        connect_ssh: bool,
        error: Option<String>,
    },
    CommandPalette { selected_idx: usize },
    Notifications,
    Settings,
    LayoutsModal { active_tab: LayoutsModalTab },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteCategory {
    Command,
    File,
    Space,
    Tab,
}

#[derive(Debug, Clone)]
pub enum PaletteAction {
    NewAgent(AgentBackend),
    OpenDiffSplit,
    OpenFileExplorerSplit,
    OpenWorktreesSplit,
    OpenKanban,
    OpenKanbanSplit,
    OpenDesignStudioSplit,
    OpenWhiteboardSplit,
    OpenApiClientSplit,
    OpenDbClientSplit,
    OpenMarkdownSplit,
    OpenBrowserSplit,
    OpenScmSplit,
    OpenCodeEditorSplit,
    OpenProjectSearchSplit,
    OpenInboxSplit,
    OpenAutomationsSplit,
    OpenFileInEditor(PathBuf),
    OpenExtension(String),
    NewWorktreeSpace,
    NewTab,
    NextTab,
    PrevTab,
    MruSwitchTab,
    ToggleMaximizePane,
    SplitRight,
    SplitDown,
    SwapPaneLeft,
    SwapPaneRight,
    SwapPaneUp,
    SwapPaneDown,
    NewSpace,
    ToggleSidebar,
    ToggleFind,
    ToggleSettings,
    ToggleNotifications,
    ToggleDevHud,
    OpenLayoutsModal,
    SaveCurrentLayout,
    ToggleTerminalIdeComposer,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    SelectSpace(SpaceId),
    SelectTab(SpaceId, TabId),
}

#[derive(Debug, Clone)]
pub struct PaletteEntry {
    pub category: PaletteCategory,
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub shortcut: Option<SharedString>,
    pub action: PaletteAction,
}

pub fn build_palette_entries(
    workspace: &WorkspaceView,
    query: &str,
    cx: &gpui::App,
) -> Vec<PaletteEntry> {
    let mut all = vec![
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Coding Agent: Emu".into(),
            detail: Some("Structured Emu agent canvas & composer split".into()),
            shortcut: Some("⌘⇧A".into()),
            action: PaletteAction::NewAgent(AgentBackend::Emu),
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Git Diff Split".into(),
            detail: Some("Live changed files & unified diff viewer".into()),
            shortcut: Some("⌘⇧G".into()),
            action: PaletteAction::OpenDiffSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open File Explorer".into(),
            detail: Some("Browse workspace files, preview code, and ask agents".into()),
            shortcut: Some("⌘⇧E".into()),
            action: PaletteAction::OpenFileExplorerSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Focus Git Worktrees".into(),
            detail: Some("Manage isolated worktree branches and launch agents".into()),
            shortcut: Some("⌘⇧B".into()),
            action: PaletteAction::OpenWorktreesSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Task Kanban Board".into(),
            detail: Some("Track todos and dispatch tasks directly to coding agents".into()),
            shortcut: Some("⌘⇧T".into()),
            action: PaletteAction::OpenKanban,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Kanban in Split".into(),
            detail: Some("Keep the board beside the current pane".into()),
            shortcut: None,
            action: PaletteAction::OpenKanbanSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Design Studio".into(),
            detail: Some("Responsive HTML artboards across Desktop, Tablet, and Phone".into()),
            shortcut: Some("⌘⇧U".into()),
            action: PaletteAction::OpenDesignStudioSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Whiteboard".into(),
            detail: Some(
                "Excalidraw-style infinite vector canvas with sketchy shapes & Emu diagramming"
                    .into(),
            ),
            shortcut: Some("⌘⇧X".into()),
            action: PaletteAction::OpenWhiteboardSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open API Client".into(),
            detail: Some("Arc-inspired HTTP & GraphQL API client".into()),
            shortcut: Some("⌘⇧H".into()),
            action: PaletteAction::OpenApiClientSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open DB Client".into(),
            detail: Some("DBDelve-inspired SQLite, Postgres, MySQL, DuckDB & Redis client".into()),
            shortcut: Some("⌘⇧L".into()),
            action: PaletteAction::OpenDbClientSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Markdown Docs".into(),
            detail: Some("Block-based Markdown notes and specifications".into()),
            shortcut: Some("⌘⇧M".into()),
            action: PaletteAction::OpenMarkdownSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Meridian Browser".into(),
            detail: Some("Native GPUI browser with live Coding Agent control API".into()),
            shortcut: Some("⌘⇧O".into()),
            action: PaletteAction::OpenBrowserSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Git".into(),
            detail: Some("Inspect worktrees, review changes, stage, commit and push".into()),
            shortcut: Some("⌘⇧S".into()),
            action: PaletteAction::OpenScmSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Code Editor".into(),
            detail: Some("Multi-tab syntax-highlighted GPUI code editor".into()),
            shortcut: Some("⌘⇧C".into()),
            action: PaletteAction::OpenCodeEditorSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Project Search".into(),
            detail: Some("Ripgrep search across project files with jump-to-line".into()),
            shortcut: Some("⌘⇧F".into()),
            action: PaletteAction::OpenProjectSearchSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Work Inbox".into(),
            detail: Some("Unified GitHub PRs, Linear, and Jira triage feed".into()),
            shortcut: Some("⌘⇧I".into()),
            action: PaletteAction::OpenInboxSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Open Automations".into(),
            detail: Some("Scheduled & one-click recurring agent automations".into()),
            shortcut: Some("⌘⇧R".into()),
            action: PaletteAction::OpenAutomationsSplit,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Git Worktree Space".into(),
            detail: Some("Create isolated Git branch worktree workspace".into()),
            shortcut: None,
            action: PaletteAction::NewWorktreeSpace,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Tab".into(),
            detail: Some("Active Space".into()),
            shortcut: Some("⌘T".into()),
            action: PaletteAction::NewTab,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Split Right".into(),
            detail: Some("Horizontal split".into()),
            shortcut: Some("⌘D".into()),
            action: PaletteAction::SplitRight,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Split Down".into(),
            detail: Some("Vertical split".into()),
            shortcut: Some("⌘⇧D".into()),
            action: PaletteAction::SplitDown,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Toggle Maximize Pane".into(),
            detail: Some("Zoom or restore the focused pane".into()),
            shortcut: Some("⌘⇧↵".into()),
            action: PaletteAction::ToggleMaximizePane,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Next Tab".into(),
            detail: Some("Cycle to next tab in active Space".into()),
            shortcut: Some("⌘⇧]".into()),
            action: PaletteAction::NextTab,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Previous Tab".into(),
            detail: Some("Cycle to previous tab in active Space".into()),
            shortcut: Some("⌘⇧[".into()),
            action: PaletteAction::PrevTab,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Switch to Recent Tab (MRU)".into(),
            detail: Some("Jump to the most recently used tab".into()),
            shortcut: Some("⌃Tab".into()),
            action: PaletteAction::MruSwitchTab,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Swap Pane Left".into(),
            detail: Some("Move active pane left".into()),
            shortcut: Some("⌘⌥⇧←".into()),
            action: PaletteAction::SwapPaneLeft,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Swap Pane Right".into(),
            detail: Some("Move active pane right".into()),
            shortcut: Some("⌘⌥⇧→".into()),
            action: PaletteAction::SwapPaneRight,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Swap Pane Up".into(),
            detail: Some("Move active pane up".into()),
            shortcut: Some("⌘⌥⇧↑".into()),
            action: PaletteAction::SwapPaneUp,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Swap Pane Down".into(),
            detail: Some("Move active pane down".into()),
            shortcut: Some("⌘⌥⇧↓".into()),
            action: PaletteAction::SwapPaneDown,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Space".into(),
            detail: Some("Create workspace group".into()),
            shortcut: Some("⌘N".into()),
            action: PaletteAction::NewSpace,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Toggle Sidebar".into(),
            detail: None,
            shortcut: Some("⌘B".into()),
            action: PaletteAction::ToggleSidebar,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Find in Terminal".into(),
            detail: None,
            shortcut: Some("⌘F".into()),
            action: PaletteAction::ToggleFind,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Appearance & Settings".into(),
            detail: None,
            shortcut: Some("⌘,".into()),
            action: PaletteAction::ToggleSettings,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Activity & Notifications".into(),
            detail: None,
            shortcut: Some("⌘⇧N".into()),
            action: PaletteAction::ToggleNotifications,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Layouts & Quick Tasks".into(),
            detail: Some("Saved split layouts, discovered project tasks & tmux sessions".into()),
            shortcut: None,
            action: PaletteAction::OpenLayoutsModal,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Save Current Split Layout".into(),
            detail: Some("Capture the active tab's split layout for 1-click reuse".into()),
            shortcut: None,
            action: PaletteAction::SaveCurrentLayout,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Toggle Terminal IDE Composer".into(),
            detail: Some(
                "Show or hide the bottom Terminaste-style command composer in terminals".into(),
            ),
            shortcut: None,
            action: PaletteAction::ToggleTerminalIdeComposer,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Toggle Dev Diagnostics HUD".into(),
            detail: Some("Floating FPS sparkline, render count, focus & keystroke inspector".into()),
            shortcut: Some("⌘⌥⇧D".into()),
            action: PaletteAction::ToggleDevHud,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Zoom In".into(),
            detail: Some("Scale full app interface larger".into()),
            shortcut: Some("⌘+".into()),
            action: PaletteAction::ZoomIn,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Zoom Out".into(),
            detail: Some("Scale full app interface smaller".into()),
            shortcut: Some("⌘-".into()),
            action: PaletteAction::ZoomOut,
        },
        PaletteEntry {
            category: PaletteCategory::Command,
            label: "Reset Zoom".into(),
            detail: Some("Reset full app zoom to 100%".into()),
            shortcut: Some("⌘0".into()),
            action: PaletteAction::ResetZoom,
        },
    ];

    let disabled_exts = &cx.global::<AppThemeState>().settings.disabled_extensions;
    for ext in workspace.extension_registry.externals() {
        if disabled_exts.iter().any(|d| d == &ext.id) {
            continue;
        }
        all.push(PaletteEntry {
            category: PaletteCategory::Command,
            label: SharedString::from(format!("Extension: {}", ext.name)),
            detail: Some(SharedString::from(ext.description.clone())),
            shortcut: ext.shortcut.clone().map(SharedString::from),
            action: PaletteAction::OpenExtension(ext.id.clone()),
        });
    }

    for space in &workspace.model.spaces {
        all.push(PaletteEntry {
            category: PaletteCategory::Space,
            label: SharedString::from(space.name.clone()),
            detail: Some(SharedString::from(space.root_dir.display().to_string())),
            shortcut: None,
            action: PaletteAction::SelectSpace(space.id),
        });
        for tab in &space.tabs {
            let title = workspace.tab_display_title(tab, cx);
            all.push(PaletteEntry {
                category: PaletteCategory::Tab,
                label: title,
                detail: Some(SharedString::from(space.name.clone())),
                shortcut: None,
                action: PaletteAction::SelectTab(space.id, tab.id),
            });
        }
    }

    let trimmed = query.trim().to_lowercase();
    if trimmed.is_empty() {
        return all;
    }
    let command_only = trimmed.starts_with('>');
    let search_term = trimmed.trim_start_matches('>').trim();

    let mut filtered: Vec<PaletteEntry> = if search_term.is_empty() {
        all
    } else {
        all.into_iter()
            .filter(|entry| {
                entry.label.to_lowercase().contains(search_term)
                    || entry
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.to_lowercase().contains(search_term))
            })
            .collect()
    };

    // Fuzzy `⌘P` Quick Open project file matches from async cached index (skip when user types `>`)
    if !command_only
        && !search_term.is_empty()
        && let Some(space) = workspace.model.active_space()
    {
        let root = space.root_dir.clone();
        let mut ranked: Vec<(i32, &str)> = workspace
            .palette_project_files
            .iter()
            .filter_map(|rel| fuzzy_score_path(rel, search_term).map(|score| (score, rel.as_str())))
            .collect();
        ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, rel) in ranked.into_iter().take(12) {
            let abs = root.join(rel);
            let name = std::path::Path::new(rel)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(rel)
                .to_string();
            filtered.push(PaletteEntry {
                category: PaletteCategory::File,
                label: SharedString::from(name),
                detail: Some(SharedString::from(rel.to_string())),
                shortcut: Some("Edit".into()),
                action: PaletteAction::OpenFileInEditor(abs),
            });
        }
    }

    filtered
}

struct StashedTerminal {
    view: Entity<TerminalView>,
    session: Entity<TerminalSession>,
    subscriptions: Vec<Subscription>,
    descriptor: PaneDescriptor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BrowserBridgeScope {
    Tab(TabId),
    PrimarySpace(SpaceId),
}

pub struct WorkspaceView {
    pub model: WorkspaceModel,
    pub activity: ActivityTracker,
    inbox_notifications: VecDeque<InboxNotificationEntry>,
    agent_pane_updated_ms: HashMap<PaneId, u64>,
    agent_pane_was_running: HashSet<PaneId>,
    pub extension_registry: ExtensionRegistry,
    pub extension_notice: Option<String>,
    pub browser_bridge: Option<Arc<BrowserControlBridge>>,
    browser_bridges: HashMap<BrowserBridgeScope, Arc<BrowserControlBridge>>,
    pub app_bridge: Option<Arc<TermEmuAppBridge>>,
    app_bridge_last_disk_root: Option<PathBuf>,
    _app_bridge_poll_task: Option<Task<()>>,
    _app_bridge_disk_task: Option<Task<()>>,
    _app_bridge_kanban_sync_task: Option<Task<()>>,
    pub titlebar_diff_stats: Option<(usize, usize)>,
    pub pane_surfaces: HashMap<PaneId, PaneSurface>,
    pub pane_sessions: HashMap<PaneId, Entity<TerminalSession>>,
    stashed_terminals: HashMap<PaneId, StashedTerminal>,
    // Tier 1 full-canvas primary views (cached per space so switching back/forth is instant)
    pub active_primary_view: Option<PrimaryViewKind>,
    pub primary_view_surfaces: HashMap<(SpaceId, PrimaryViewKind), PaneSurface>,
    primary_view_subscriptions: HashMap<(SpaceId, PrimaryViewKind), Vec<Subscription>>,
    pub maximized_pane: Option<PaneId>,
    pub mru_tabs: Vec<(SpaceId, TabId)>,
    pub confirming_delete_space: Option<SpaceId>,
    pub palette_project_files: Vec<String>,
    _palette_files_task: Option<Task<()>>,
    pub overlay: OverlayKind,

    // Real reusable TextInput entities for every non-terminal text field
    pub filter_input: Entity<TextInput>,
    pub rename_input: Entity<TextInput>,
    pub renaming_tab: Option<TabId>,
    pub palette_input: Entity<TextInput>,
    pub new_space_name_input: Entity<TextInput>,
    pub new_space_dir_input: Entity<TextInput>,
    pub new_space_branch_input: Entity<TextInput>,
    pub new_space_ssh_host_input: Entity<TextInput>,

    // Settings Studio state & inputs
    pub settings_category: SettingsCategory,
    pub settings_focus_handle: FocusHandle,
    pub settings_search_input: Entity<TextInput>,
    pub settings_shell_input: Entity<TextInput>,
    pub settings_semantic_chars_input: Entity<TextInput>,
    pub settings_prompt_glyph_input: Entity<TextInput>,
    pub settings_m3_seed_input: Entity<TextInput>,
    pub settings_omp_binary_input: Entity<TextInput>,
    pub settings_agent_flags_input: Entity<TextInput>,
    pub settings_pi_binary_input: Entity<TextInput>,
    pub settings_sidebar_scroll_handle: ScrollHandle,
    pub settings_scroll_handle: ScrollHandle,
    pub settings_reset_confirm: bool,
    pub settings_agent_reset_confirm: bool,
    pub settings_mcp_servers: Vec<McpServerEntry>,
    pub settings_skills: Vec<SkillEntry>,
    pub settings_mcp_loading: bool,
    pub discovered_agent_configs: AgentConfigDiscovery,
    pub settings_agent_configs_loading: bool,
    pub discovered_pi_resources: PiResourceDiscovery,
    pub settings_pi_resources_loading: bool,
    pub pi_sync_status: Option<String>,
    pub settings_diagnostics: Option<WorkspaceDiagnostics>,
    pub settings_diagnostics_loading: bool,
    pub detected_shells: Vec<String>,
    pub default_shell_valid: bool,
    _settings_mcp_task: Option<Task<()>>,
    _agent_configs_task: Option<Task<()>>,
    _pi_resources_task: Option<Task<()>>,
    _pi_sync_task: Option<Task<()>>,
    _settings_diagnostics_task: Option<Task<()>>,
    _settings_shells_task: Option<Task<()>>,
    _titlebar_diff_task: Option<Task<()>>,
    kanban_worktree_inflight: HashSet<TaskId>,

    // Scroll handles for scrollable lists
    pub sidebar_scroll_handle: ScrollHandle,
    pub palette_scroll_handle: ScrollHandle,
    pub notifications_scroll_handle: ScrollHandle,
    pub layouts_scroll_handle: ScrollHandle,
    pub pane_launcher_popup: bezel::ui::popover::Popup<()>,
    pub collapsed_pane_groups: HashSet<TabId>,
    pub sidebar_filter_open: bool,

    // Dev Diagnostics HUD state (zero frame/key overhead when closed)
    pub dev_hud_open: bool,
    pub dev_hud: DevHudState,

    // Termy-inspired Saved Split Layouts, Quick Tasks & Tmux modal state
    pub layouts_name_input: Entity<TextInput>,
    pub layouts_list: Vec<SavedWorkspaceLayout>,
    pub layouts_loading: bool,
    pub layouts_status: Option<String>,
    pub quick_tasks: Vec<QuickTask>,
    pub quick_tasks_loading: bool,
    pub tmux_available: Option<bool>,
    pub tmux_sessions: Vec<TmuxSessionInfo>,
    pub tmux_loading: bool,
    pub tmux_error: Option<String>,
    _layouts_refresh_task: Option<Task<()>>,
    _layouts_save_task: Option<Task<()>>,

    // Native GPUI drag-and-drop visual state + live split resizing + prepainted bounds
    pub dragged_pane_source: Option<PaneId>,
    pub pane_drop_target: Option<(PaneId, PaneDropZone)>,
    pub active_split_resize: Option<(SplitId, SplitAxis)>,
    pub dragging_sidebar: bool,
    pub split_bounds: Rc<RefCell<HashMap<SplitId, Bounds<Pixels>>>>,
    pub canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,

    // Focus, subscriptions, and debounced background persistence
    focus_handle: FocusHandle,
    last_focused_pane: Option<PaneId>,
    session_path: Option<PathBuf>,
    persist_write_lock: Arc<Mutex<()>>,
    persist_task: Option<Task<()>>,
    pane_subscriptions: HashMap<PaneId, Vec<Subscription>>,
    _subscriptions: Vec<Subscription>,
    _idle_monitor_task: Task<()>,
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceView {
    pub fn new(model: WorkspaceModel, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let settings_focus_handle = cx.focus_handle();
        let filter_input =
            cx.new(|cx| TextInput::new("Filter threads & apps…", cx).with_font_size(px(12.0)));
        let rename_input =
            cx.new(|cx| TextInput::new("Thread or group name…", cx).with_font_size(px(12.0)));
        let palette_input = cx.new(|cx| {
            TextInput::new("Type a command or jump to a Space / Tab...", cx)
                .with_font_size(px(13.5))
        });
        let new_space_name_input =
            cx.new(|cx| TextInput::new("e.g. Project: backend", cx).with_font_size(px(12.5)));
        let new_space_dir_input =
            cx.new(|cx| TextInput::new("e.g. ~/projects/backend", cx).with_font_size(px(12.5)));
        let new_space_branch_input =
            cx.new(|cx| TextInput::new("e.g. feat/agent-ui", cx).with_font_size(px(12.5)));
        let new_space_ssh_host_input =
            cx.new(|cx| TextInput::new("e.g. dev@prod-box or my-server", cx).with_font_size(px(12.5)));
        let layouts_name_input =
            cx.new(|cx| TextInput::new("Layout name (e.g. Review Stack)", cx).with_font_size(px(12.0)));
        let settings_search_input =
            cx.new(|cx| TextInput::new("Search settings...", cx).with_font_size(px(11.5)));
        let settings_shell_input =
            cx.new(|cx| TextInput::new("/bin/zsh (empty = $SHELL)", cx).with_font_size(px(12.0)));
        let settings_semantic_chars_input =
            cx.new(|cx| TextInput::new("Word stop characters...", cx).with_font_size(px(12.0)));
        let settings_prompt_glyph_input =
            cx.new(|cx| TextInput::new("One or two columns: »", cx).with_font_size(px(12.0)));
        let settings_m3_seed_input =
            cx.new(|cx| TextInput::new("Custom seed hex (e.g. #6750A4)", cx).with_font_size(px(12.0)));
        let settings_omp_binary_input =
            cx.new(|cx| TextInput::new("omp (auto-detected)", cx).with_font_size(px(12.0)));
        let settings_agent_flags_input = cx.new(|cx| {
            TextInput::new("Extra CLI flags (e.g. --verbose)", cx).with_font_size(px(12.0))
        });
        let settings_pi_binary_input = cx.new(|cx| {
            TextInput::new("pi (falls back to omp)", cx).with_font_size(px(12.0))
        });

        let mut subscriptions = Vec::new();

        // Observe Global theme/settings updates
        subscriptions.push(cx.observe_global::<AppThemeState>(|_this, cx| cx.notify()));

        // Save session cleanly on any macOS quit path (Cmd+Q, Dock Quit, Menu Quit)
        subscriptions.push(cx.on_app_quit(|this, cx| {
            this.persist_sync(cx);
            async {}
        }));

        // Save session cleanly when user clicks the red traffic-light close button
        let weak_self = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_window, cx| {
            if let Some(entity) = weak_self.upgrade() {
                entity.update(cx, |this, cx| {
                    this.persist_sync(cx);
                });
            }
            true
        });

        // Subscribe to Layouts modal save-layout name input
        subscriptions.push(cx.subscribe_in(
            &layouts_name_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if this.layouts_status.take().is_some() {
                        cx.notify();
                    }
                }
                TextInputEvent::Submit => this.save_current_tab_as_layout(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        // Subscribe to Filter tabs TextInput
        subscriptions.push(cx.subscribe_in(
            &filter_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Cancel => this.clear_filter(window, cx),
                TextInputEvent::Submit => {
                    let query = this.filter_input.read(cx).value().to_string();
                    let live = this.collect_live_titles(cx);
                    let matches = this.model.filter_spaces(&query, &live);
                    if let Some(first_space) = matches.first()
                        && let Some(&first_tab) = first_space.matching_tabs.first()
                    {
                        this.select_tab(first_space.space_id, first_tab, window, cx);
                    } else {
                        this.focus_active_terminal(window, cx);
                    }
                }
                _ => {}
            },
        ));

        // Subscribe to inline Tab Rename TextInput
        subscriptions.push(cx.subscribe_in(
            &rename_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Submit => {
                    if let Some(tab_id) = this.renaming_tab.take() {
                        let new_title = this.rename_input.read(cx).value().to_string();
                        this.model.rename_tab(tab_id, Some(new_title));
                        this.schedule_persist(cx);
                    }
                    this.focus_active_terminal(window, cx);
                }
                TextInputEvent::Cancel => {
                    this.renaming_tab = None;
                    this.focus_active_terminal(window, cx);
                }
                _ => {}
            },
        ));

        // Subscribe to Command Palette TextInput
        subscriptions.push(cx.subscribe_in(
            &palette_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if let OverlayKind::CommandPalette { selected_idx } = &mut this.overlay {
                        *selected_idx = 0;
                        this.palette_scroll_handle.scroll_to_item(0);
                        cx.notify();
                    }
                }
                TextInputEvent::MoveUp => this.move_palette_selection(-1, cx),
                TextInputEvent::MoveDown => this.move_palette_selection(1, cx),
                TextInputEvent::Submit => this.confirm_palette_selection(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        // Subscribe to New Space Name, Directory & Worktree Branch TextInputs
        let dir_for_tab = new_space_dir_input.clone();
        subscriptions.push(cx.subscribe_in(
            &new_space_name_input,
            window,
            move |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if let OverlayKind::NewSpace { error, .. } = &mut this.overlay {
                        *error = None;
                        cx.notify();
                    }
                }
                TextInputEvent::Tab | TextInputEvent::ShiftTab => {
                    dir_for_tab.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::Submit => this.submit_new_space(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        let name_for_tab = new_space_name_input.clone();
        let branch_for_tab = new_space_branch_input.clone();
        let ssh_for_tab = new_space_ssh_host_input.clone();
        subscriptions.push(cx.subscribe_in(
            &new_space_dir_input,
            window,
            move |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if let OverlayKind::NewSpace { error, .. } = &mut this.overlay {
                        *error = None;
                        cx.notify();
                    }
                }
                TextInputEvent::Tab => {
                    if matches!(
                        this.overlay,
                        OverlayKind::NewSpace {
                            connect_ssh: true,
                            ..
                        }
                    ) {
                        ssh_for_tab.update(cx, |input, cx| input.focus(window, cx));
                    } else if matches!(
                        this.overlay,
                        OverlayKind::NewSpace {
                            create_worktree: true,
                            ..
                        }
                    ) {
                        branch_for_tab.update(cx, |input, cx| input.focus(window, cx));
                    } else {
                        name_for_tab.update(cx, |input, cx| input.focus(window, cx));
                    }
                }
                TextInputEvent::ShiftTab => {
                    name_for_tab.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::Submit => this.submit_new_space(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        let name_from_branch = new_space_name_input.clone();
        let dir_from_branch = new_space_dir_input.clone();
        subscriptions.push(cx.subscribe_in(
            &new_space_branch_input,
            window,
            move |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if let OverlayKind::NewSpace { error, .. } = &mut this.overlay {
                        *error = None;
                        cx.notify();
                    }
                }
                TextInputEvent::Tab => {
                    name_from_branch.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::ShiftTab => {
                    dir_from_branch.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::Submit => this.submit_new_space(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        let name_from_ssh = new_space_name_input.clone();
        let dir_from_ssh = new_space_dir_input.clone();
        subscriptions.push(cx.subscribe_in(
            &new_space_ssh_host_input,
            window,
            move |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    if let OverlayKind::NewSpace { error, .. } = &mut this.overlay {
                        *error = None;
                        cx.notify();
                    }
                }
                TextInputEvent::Tab => {
                    name_from_ssh.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::ShiftTab => {
                    dir_from_ssh.update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::Submit => this.submit_new_space(window, cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_m3_seed_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Submit => this.apply_m3_seed_from_input(cx),
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        // Settings Studio input subscriptions
        subscriptions.push(cx.subscribe_in(
            &settings_search_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.settings_scroll_handle.scroll_to_item(0);
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if close_pi_settings_transient_ui(0) {
                        cx.notify();
                    } else if !this.settings_search_input.read(cx).value().is_empty() {
                        this.settings_search_input
                            .update(cx, |input, cx| input.clear(cx));
                        cx.notify();
                    } else {
                        this.close_overlay(window, cx);
                    }
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_shell_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Submit => {
                    let val = this.settings_shell_input.read(cx).value().to_string();
                    this.mutate_settings(
                        |settings| {
                            let trimmed = val.trim();
                            settings.default_shell = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        },
                        cx,
                    );
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_semantic_chars_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    let val = this
                        .settings_semantic_chars_input
                        .read(cx)
                        .value()
                        .to_string();
                    if !val.is_empty() {
                        this.mutate_settings(
                            |settings| settings.semantic_escape_chars = val.clone(),
                            cx,
                        );
                    }
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_prompt_glyph_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    let val = this
                        .settings_prompt_glyph_input
                        .read(cx)
                        .value()
                        .to_string();
                    this.mutate_settings(
                        |settings| settings.prompt.custom_prompt_glyph = val.clone(),
                        cx,
                    );
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_omp_binary_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    let val = this
                        .settings_omp_binary_input
                        .read(cx)
                        .value()
                        .to_string();
                    this.mutate_settings(
                        |settings| {
                            let trimmed = val.trim();
                            settings.agent_config.custom_omp_binary = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        },
                        cx,
                    );
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_agent_flags_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    let val = this
                        .settings_agent_flags_input
                        .read(cx)
                        .value()
                        .to_string();
                    this.mutate_settings(
                        |settings| settings.agent_config.extra_cli_flags = val.clone(),
                        cx,
                    );
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_pi_binary_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    let val = this.settings_pi_binary_input.read(cx).value().to_string();
                    this.mutate_settings(
                        |settings| {
                            let trimmed = val.trim();
                            settings.agent_config.custom_pi_binary = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        },
                        cx,
                    );
                }
                TextInputEvent::Cancel => this.close_overlay(window, cx),
                _ => {}
            },
        ));

        // Background 500ms tick using GPUI executor timer to transition `Working -> Idle`
        let idle_monitor_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let res = this.update(cx, |workspace, cx| {
                    let timeout_ms = cx.global::<AppThemeState>().settings.idle_timeout_ms;
                    let changed = workspace
                        .activity
                        .check_idle_transitions(now_unix_ms(), timeout_ms);
                    if !changed.is_empty() {
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        });

        let initial_ext_root = model.active_space().map(|s| s.root_dir.clone());
        let extension_registry = ExtensionRegistry::discover(initial_ext_root.as_deref());
        let browser_bridge = BrowserControlBridge::start().ok().map(Arc::new);
        let app_bridge = cx
            .try_global::<AppBridgeGlobal>()
            .map(|g| Arc::clone(&g.0))
            .or_else(|| TermEmuAppBridge::start().ok().map(Arc::new));

        // Auto-install/update the built-in `termemu-app` agent skill off the UI thread.
        cx.background_executor()
            .spawn(async move {
                let _ = sync_termemu_agent_skills();
            })
            .detach();

        // Lightweight 180ms poll loop draining app-wide agent control commands onto the UI thread.
        let app_bridge_poll_task = app_bridge.clone().map(|bridge| {
            cx.spawn_in(window, async move |this, cx| {
                let mut tick_counter: u32 = 0;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    tick_counter = tick_counter.wrapping_add(1);
                    let has_cmds = bridge.has_pending_commands();
                    let periodic_refresh = tick_counter.is_multiple_of(6);
                    if !has_cmds && !periodic_refresh {
                        continue;
                    }
                    let alive = this
                        .update_in(cx, |workspace, window, cx| {
                            if has_cmds {
                                let cmds = bridge.drain_commands();
                                for cmd in cmds {
                                    workspace.execute_app_bridge_command(cmd, window, cx);
                                }
                                workspace.refresh_app_bridge_snapshot(cx);
                            } else if periodic_refresh {
                                workspace.refresh_app_bridge_snapshot(cx);
                                let current_root = workspace
                                    .model
                                    .active_space()
                                    .map(|s| s.root_dir.clone());
                                if current_root != workspace.app_bridge_last_disk_root {
                                    workspace.refresh_app_bridge_disk_assets(cx);
                                }
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            })
        });

        let initial_mru_tabs = model
            .active_tab()
            .map(|tab| vec![(model.active_space_id, tab.id)])
            .unwrap_or_default();

        let mut workspace = Self {
            model,
            activity: ActivityTracker::new(),
            inbox_notifications: VecDeque::new(),
            agent_pane_updated_ms: HashMap::new(),
            agent_pane_was_running: HashSet::new(),
            extension_registry,
            extension_notice: None,
            browser_bridge,
            browser_bridges: HashMap::new(),
            app_bridge,
            app_bridge_last_disk_root: None,
            _app_bridge_poll_task: app_bridge_poll_task,
            _app_bridge_disk_task: None,
            _app_bridge_kanban_sync_task: None,
            titlebar_diff_stats: None,
            pane_surfaces: HashMap::new(),
            pane_sessions: HashMap::new(),
            stashed_terminals: HashMap::new(),
            active_primary_view: None,
            primary_view_surfaces: HashMap::new(),
            primary_view_subscriptions: HashMap::new(),
            maximized_pane: None,
            mru_tabs: initial_mru_tabs,
            confirming_delete_space: None,
            palette_project_files: Vec::new(),
            _palette_files_task: None,
            overlay: OverlayKind::None,
            filter_input,
            rename_input,
            renaming_tab: None,
            palette_input,
            new_space_name_input,
            new_space_dir_input,
            new_space_branch_input,
            new_space_ssh_host_input,
            settings_category: SettingsCategory::default(),
            settings_focus_handle,
            settings_search_input,
            settings_shell_input,
            settings_semantic_chars_input,
            settings_prompt_glyph_input,
            settings_m3_seed_input,
            settings_omp_binary_input,
            settings_agent_flags_input,
            settings_pi_binary_input,
            settings_sidebar_scroll_handle: ScrollHandle::new(),
            settings_scroll_handle: ScrollHandle::new(),
            settings_reset_confirm: false,
            settings_agent_reset_confirm: false,
            settings_mcp_servers: Vec::new(),
            settings_skills: Vec::new(),
            settings_mcp_loading: false,
            discovered_agent_configs: AgentConfigDiscovery::default(),
            settings_agent_configs_loading: false,
            discovered_pi_resources: PiResourceDiscovery::default(),
            settings_pi_resources_loading: false,
            pi_sync_status: None,
            settings_diagnostics: None,
            settings_diagnostics_loading: false,
            detected_shells: Vec::new(),
            default_shell_valid: true,
            _settings_mcp_task: None,
            _agent_configs_task: None,
            _pi_resources_task: None,
            _pi_sync_task: None,
            _settings_diagnostics_task: None,
            _settings_shells_task: None,
            _titlebar_diff_task: None,
            kanban_worktree_inflight: HashSet::new(),
            sidebar_scroll_handle: ScrollHandle::new(),
            palette_scroll_handle: ScrollHandle::new(),
            notifications_scroll_handle: ScrollHandle::new(),
            layouts_scroll_handle: ScrollHandle::new(),
            pane_launcher_popup: bezel::ui::popover::Popup::default(),
            collapsed_pane_groups: HashSet::new(),
            sidebar_filter_open: false,
            dev_hud_open: false,
            dev_hud: DevHudState::new(),
            layouts_name_input,
            layouts_list: builtin_workspace_layouts(),
            layouts_loading: false,
            layouts_status: None,
            quick_tasks: Vec::new(),
            quick_tasks_loading: false,
            tmux_available: None,
            tmux_sessions: Vec::new(),
            tmux_loading: false,
            tmux_error: None,
            _layouts_refresh_task: None,
            _layouts_save_task: None,
            dragged_pane_source: None,
            pane_drop_target: None,
            active_split_resize: None,
            dragging_sidebar: false,
            split_bounds: Rc::new(RefCell::new(HashMap::new())),
            canvas_bounds: Rc::new(Cell::new(None)),
            focus_handle,
            last_focused_pane: None,
            session_path: default_session_path(),
            persist_write_lock: Arc::new(Mutex::new(())),
            persist_task: None,
            pane_subscriptions: HashMap::new(),
            _subscriptions: subscriptions,
            _idle_monitor_task: idle_monitor_task,
        };

        workspace.ensure_active_tab_panes_spawned(window, cx);
        workspace.focus_active_terminal(window, cx);
        workspace.refresh_titlebar_diff_stats(cx);
        workspace.refresh_app_bridge_snapshot(cx);
        workspace.refresh_app_bridge_disk_assets(cx);
        workspace
    }

    fn is_overlay_open(&self) -> bool {
        !matches!(self.overlay, OverlayKind::None)
    }

    /// Schedules a debounced (300ms) background disk write so UI threads never block on file I/O.
    pub fn schedule_persist(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.session_path.clone() else {
            return;
        };
        let write_lock = Arc::clone(&self.persist_write_lock);

        self.persist_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;

            let snapshot = this
                .update(cx, |workspace, cx| {
                    let settings = cx.global::<AppThemeState>().settings.clone();
                    PersistedSession::new(workspace.model.clone(), settings)
                })
                .ok();

            if let Some(session) = snapshot {
                let result = cx
                    .background_spawn(async move {
                        let _guard = write_lock.lock();
                        save_session(&path, &session)
                    })
                    .await;
                if let Err(err) = result {
                    tracing::warn!("Failed to persist session: {}", err);
                }
            }
        }));
    }

    /// Synchronously flushes dirty markdown notes and session state to disk
    /// (used strictly on window close / app quit).
    pub fn persist_sync(&mut self, cx: &mut Context<Self>) {
        self.persist_task = None;
        for surface in self.pane_surfaces.values().chain(self.primary_view_surfaces.values()) {
            if let PaneSurface::Agent(view) = surface {
                let agent = view.read(cx);
                if let Some(id) = agent.flush_history()
                    && let Some(PaneDescriptor::Agent { session_id, .. }) = self.model.panes.get_mut(&agent.pane_id)
                {
                    *session_id = Some(id);
                }
            }
        }
        let markdown_views: Vec<Entity<MarkdownEditorView>> = self
            .pane_surfaces
            .values()
            .chain(self.primary_view_surfaces.values())
            .filter_map(|surface| match surface {
                PaneSurface::MarkdownEditor(view) => Some(view.clone()),
                _ => None,
            })
            .collect();
        for view in markdown_views {
            view.update(cx, |md, cx| md.flush_sync(cx));
        }

        if let Some(path) = &self.session_path {
            let settings = cx.global::<AppThemeState>().settings.clone();
            let session = PersistedSession::new(self.model.clone(), settings);
            let _guard = self.persist_write_lock.lock();
            if let Err(err) = save_session(path, &session) {
                tracing::warn!("Failed to persist session on shutdown: {}", err);
            }
        }
    }

    fn ensure_pane_spawned(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane_surfaces.contains_key(&pane_id) {
            return;
        }
        let settings = cx.global::<AppThemeState>().settings.clone();
        let runtime_opts = TerminalRuntimeOptions::from_settings(&settings);
        let desc = self
            .model
            .panes
            .get(&pane_id)
            .cloned()
            .unwrap_or_else(|| PaneDescriptor::terminal(self.model.focused_pane_cwd()));

        match desc {
            PaneDescriptor::Terminal {
                cwd,
                shell,
                command,
            } => {
                let spawn_cfg = TerminalSpawnConfig {
                    cwd,
                    shell: shell.or_else(|| settings.default_shell.clone()),
                    command,
                    cols: 80,
                    rows: 24,
                    scrollback_lines: settings.scrollback_lines,
                    runtime: Some(runtime_opts.clone()),
                };

                let fallback_cwd = spawn_cfg.cwd.clone();
                let session = cx.new(|cx| match TerminalSession::spawn(pane_id, spawn_cfg, cx) {
                    Ok(session) => session,
                    Err(err) => {
                        tracing::error!("Failed to spawn PTY for pane {}: {}", pane_id, err);
                        let fallback = TerminalSpawnConfig {
                            cwd: std::env::temp_dir(),
                            shell: Some("/bin/sh".to_string()),
                            command: None,
                            cols: 80,
                            rows: 24,
                            scrollback_lines: 2000,
                            runtime: Some(runtime_opts),
                        };
                        match TerminalSession::spawn(pane_id, fallback, cx) {
                            Ok(session) => session,
                            Err(fallback_err) => {
                                tracing::error!(
                                    "Fallback /bin/sh PTY spawn also failed: {}",
                                    fallback_err
                                );
                                TerminalSession::new_headless(
                                    fallback_cwd,
                                    Some(fallback_err.to_string()),
                                )
                            }
                        }
                    }
                });

                let session_sub =
                    cx.subscribe_in(&session, window, Self::on_terminal_session_event);
                let session_clone = session.clone();
                let view = cx.new(|cx| TerminalView::new(pane_id, session_clone, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_terminal_view_event);

                self.activity.register_pane(pane_id);
                self.pane_sessions.insert(pane_id, session);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::Terminal(view));
                self.pane_subscriptions
                    .insert(pane_id, vec![session_sub, view_sub]);
            }
            PaneDescriptor::Agent {
                cwd,
                backend,
                mode,
                effort,
                session_id,
            } => {
                let bridge = self.browser_bridge_for_pane(pane_id);
                let app_bridge = self.app_bridge.clone();
                let view = cx.new(|cx| {
                    let mut v =
                        AgentView::new(pane_id, cwd, backend, mode, effort, session_id, window, cx);
                    if let Some(b) = bridge {
                        v.set_browser_bridge(b);
                    }
                    if let Some(ab) = app_bridge {
                        v.set_app_bridge(ab);
                    }
                    v
                });
                let view_sub = cx.subscribe_in(&view, window, Self::on_agent_view_event);

                self.activity.register_pane(pane_id);
                self.agent_pane_updated_ms.insert(pane_id, now_unix_ms());
                self.pane_surfaces.insert(pane_id, PaneSurface::Agent(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
                self.sync_all_inbox_views(cx);
            }
            PaneDescriptor::DiffView { repo_root } => {
                let view = cx.new(|cx| DiffView::new(pane_id, repo_root, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_diff_view_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces.insert(pane_id, PaneSurface::Diff(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::FileExplorer { root_dir } => {
                let view = cx.new(|cx| FileExplorerView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_file_explorer_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::FileExplorer(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::Kanban { .. } => {
                let (space_id, space_name, initial_tasks, initial_sync) = self
                    .model
                    .find_pane_location(pane_id)
                    .and_then(|(sid, _)| self.model.spaces.iter().find(|s| s.id == sid))
                    .or_else(|| self.model.active_space())
                    .map(|s| (s.id, s.name.clone(), s.tasks.clone(), s.kanban_sync.clone()))
                    .unwrap_or_else(|| {
                        (
                            self.model.active_space_id,
                            "Workspace".to_string(),
                            Vec::new(),
                            term_core::KanbanSyncConfig::default(),
                        )
                    });
                let initial_running = self.collect_running_agent_panes(cx);

                let view = cx.new(|cx| {
                    KanbanView::new(
                        pane_id,
                        space_id,
                        space_name,
                        initial_tasks,
                        initial_sync,
                        window,
                        cx,
                    )
                });
                view.update(cx, |kb, cx| kb.set_running_panes(initial_running, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_kanban_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::Kanban(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::DesignStudio { root_dir } => {
                let view = cx.new(|cx| DesignStudioView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_design_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::DesignStudio(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::Whiteboard {
                root_dir,
                file_path,
            } => {
                let agent_config = cx.global::<AppThemeState>().settings.agent_config.clone();
                let view = cx.new(|cx| {
                    WhiteboardView::new(root_dir, file_path, agent_config, window, cx)
                });
                let view_sub = cx.subscribe_in(&view, window, Self::on_whiteboard_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::Whiteboard(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::ApiClient { root_dir } => {
                let view = cx.new(|cx| ApiClientView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_api_client_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::ApiClient(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::DbClient {
                root_dir,
                initial_path,
            } => {
                let view =
                    cx.new(|cx| DbClientView::new(pane_id, root_dir, initial_path, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_db_client_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::DbClient(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::MarkdownEditor { root_dir } => {
                let view = cx.new(|cx| MarkdownEditorView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_markdown_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::MarkdownEditor(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::Browser {
                root_dir,
                initial_url,
            } => {
                if let Some(bridge) = self.browser_bridge_for_pane(pane_id) {
                    let view = cx.new(|cx| {
                        BrowserView::new(pane_id, root_dir, bridge, initial_url, window, cx)
                    });
                    let view_sub = cx.subscribe_in(&view, window, Self::on_browser_event);

                    self.activity.register_pane(pane_id);
                    self.pane_surfaces
                        .insert(pane_id, PaneSurface::Browser(view));
                    self.pane_subscriptions.insert(pane_id, vec![view_sub]);
                }
            }
            PaneDescriptor::SourceControl { repo_root } | PaneDescriptor::Worktrees { repo_root } => {
                let view = cx.new(|cx| ScmView::new(pane_id, repo_root, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_scm_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::SourceControl(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::CodeEditor {
                root_dir,
                file_path,
                line,
            } => {
                let view = cx.new(|cx| {
                    CodeEditorView::new(pane_id, root_dir, file_path, line, window, cx)
                });
                let view_sub = cx.subscribe_in(&view, window, Self::on_code_editor_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::CodeEditor(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::ProjectSearch { root_dir } => {
                let view = cx.new(|cx| ProjectSearchView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_project_search_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::ProjectSearch(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::Inbox { root_dir } => {
                let initial_feed = self.collect_inbox_live_feed(cx);
                let view = cx.new(|cx| InboxView::new(pane_id, root_dir, initial_feed, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_inbox_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces.insert(pane_id, PaneSurface::Inbox(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::Automations { root_dir } => {
                let view = cx.new(|cx| AutomationsView::new(pane_id, root_dir, window, cx));
                let view_sub = cx.subscribe_in(&view, window, Self::on_automations_event);

                self.activity.register_pane(pane_id);
                self.pane_surfaces
                    .insert(pane_id, PaneSurface::Automations(view));
                self.pane_subscriptions.insert(pane_id, vec![view_sub]);
            }
            PaneDescriptor::SurfaceExtension {
                extension_id,
                root_dir,
            } => {
                if let Some(manifest) = self.extension_registry.get(&extension_id).cloned() {
                    let view = cx.new(|cx| SurfaceView::new(pane_id, manifest, root_dir, cx));
                    let view_sub = cx.subscribe_in(&view, window, Self::on_surface_event);

                    self.activity.register_pane(pane_id);
                    self.pane_surfaces
                        .insert(pane_id, PaneSurface::SurfaceExtension(view));
                    self.pane_subscriptions.insert(pane_id, vec![view_sub]);
                }
            }
        }
    }

    fn ensure_active_tab_panes_spawned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane_ids: Vec<PaneId> = self
            .model
            .active_tab()
            .map(|tab| tab.pane_ids())
            .unwrap_or_default();
        for pane_id in pane_ids {
            self.ensure_pane_spawned(pane_id, window, cx);
        }
        self.sync_active_pane_flags(cx);
    }

    /// Updates only the previously-focused and newly-focused pane views (O(1) instead of O(N)).
    fn sync_active_pane_flags(&mut self, cx: &mut Context<Self>) {
        let next_focused = self.model.focused_pane_id();
        if self.last_focused_pane != next_focused {
            if let Some(prev_id) = self.last_focused_pane
                && let Some(PaneSurface::Terminal(prev_view)) = self.pane_surfaces.get(&prev_id)
            {
                prev_view.update(cx, |view, cx| view.set_active_pane(false, cx));
            }
            if let Some(next_id) = next_focused
                && let Some(PaneSurface::Terminal(next_view)) = self.pane_surfaces.get(&next_id)
            {
                next_view.update(cx, |view, cx| view.set_active_pane(true, cx));
            }
            self.last_focused_pane = next_focused;
        }
    }

    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming_tab = None;
        if let Some(kind) = self.active_primary_view.clone() {
            let space_id = self.model.active_space_id;
            self.ensure_primary_view_spawned(space_id, &kind, window, cx);
            self.focus_primary_view(space_id, &kind, window, cx);
            cx.notify();
            return;
        }
        self.record_active_tab_mru();
        self.ensure_active_tab_panes_spawned(window, cx);
        if let Some(pane_id) = self.model.focused_pane_id() {
            self.activity.mark_focused(pane_id);
            if let Some(surface) = self.pane_surfaces.get(&pane_id).cloned() {
                match surface {
                    PaneSurface::Terminal(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::Agent(view) => {
                        view.update(cx, |agent, cx| agent.focus_composer(window, cx));
                    }
                    PaneSurface::Diff(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::FileExplorer(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::Kanban(view) => {
                        view.update(cx, |kanban, cx| kanban.focus_new_task_input(window, cx));
                    }
                    PaneSurface::DesignStudio(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::Whiteboard(view) => {
                        view.read(cx).focus(window);
                    }
                    PaneSurface::ApiClient(view) => {
                        let handle = view.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    }
                    PaneSurface::DbClient(view) => {
                        view.update(cx, |db, cx| db.focus_view(window, cx));
                    }
                    PaneSurface::MarkdownEditor(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::Browser(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::SourceControl(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::CodeEditor(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::ProjectSearch(view) => {
                        view.update(cx, |s, cx| s.focus_query(window, cx));
                    }
                    PaneSurface::Inbox(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::Automations(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                    PaneSurface::SurfaceExtension(view) => {
                        let handle = view.read(cx).focus_handle.clone();
                        window.focus(&handle, cx);
                    }
                }
            }
        } else {
            // No-pane state: keep root focused so global shortcuts (⌘T, ⌘⇧A, ⌘K, etc.) work immediately
            window.focus(&self.focus_handle, cx);
        }
        crate::macos_webview::focus_parent_window_view(window);
        self.sync_active_pane_flags(cx);
        cx.notify();
    }

    fn drop_panes(&mut self, pane_ids: &[PaneId], cx: &mut Context<Self>) {
        let mut dropped_agent = false;
        for pane_id in pane_ids {
            self.pane_subscriptions.remove(pane_id);
            self.agent_pane_updated_ms.remove(pane_id);
            self.agent_pane_was_running.remove(pane_id);
            if let Some(session) = self.pane_sessions.remove(pane_id) {
                session.read(cx).engine.kill();
            }
            if let Some(stashed) = self.stashed_terminals.remove(pane_id) {
                stashed.session.read(cx).engine.kill();
            }
            match self.pane_surfaces.remove(pane_id) {
                Some(PaneSurface::Agent(agent_view)) => {
                    agent_view.read(cx).flush_history();
                    agent_view.read(cx).stop();
                    dropped_agent = true;
                }
                Some(PaneSurface::Browser(browser_view)) => {
                    browser_view.update(cx, |bv, _cx| bv.detach_host());
                }
                Some(PaneSurface::DesignStudio(design_view)) => {
                    design_view.update(cx, |dv, cx| dv.set_host_visible(false, cx));
                }
                _ => {}
            }
            self.activity.remove_pane(*pane_id);
            if self.last_focused_pane == Some(*pane_id) {
                self.last_focused_pane = None;
            }
            if self.dragged_pane_source == Some(*pane_id) {
                self.dragged_pane_source = None;
                self.pane_drop_target = None;
            }
        }
        let mut unlinked = false;
        for space in &mut self.model.spaces {
            unlinked |= unlink_closed_panes(&mut space.tasks, pane_ids);
        }
        if dropped_agent || unlinked {
            for surface in self.pane_surfaces.values().chain(self.primary_view_surfaces.values()) {
                if let PaneSurface::Kanban(board) = surface {
                    board.update(cx, |kb, cx| {
                        for &pid in pane_ids {
                            kb.set_pane_running(pid, false, cx);
                        }
                    });
                }
            }
            self.sync_all_kanban_views(None, cx);
        }
        self.prune_unused_browser_bridges();
    }

    fn transform_pane_to_agent(
        &mut self,
        pane_id: PaneId,
        backend: AgentBackend,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self
            .pane_sessions
            .get(&pane_id)
            .map(|session| session.read(cx).cwd.clone())
            .or_else(|| self.model.panes.get(&pane_id).map(|p| p.cwd().to_path_buf()))
            .unwrap_or_else(|| self.model.focused_pane_cwd());

        // Stash the live terminal so the user can toggle back to their shell with zero state loss
        if let Some(PaneSurface::Terminal(term_view)) = self.pane_surfaces.remove(&pane_id)
            && let Some(term_session) = self.pane_sessions.remove(&pane_id)
        {
            let term_subs = self.pane_subscriptions.remove(&pane_id).unwrap_or_default();
            let prev_desc = self
                .model
                .panes
                .get(&pane_id)
                .cloned()
                .unwrap_or_else(|| PaneDescriptor::terminal(cwd.clone()));
            self.stashed_terminals.insert(
                pane_id,
                StashedTerminal {
                    view: term_view,
                    session: term_session,
                    subscriptions: term_subs,
                    descriptor: prev_desc,
                },
            );
        }

        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        let default_mode = agent_cfg.default_mode;
        let default_effort = agent_cfg.default_effort;
        let agent_desc = PaneDescriptor::Agent {
            cwd: cwd.clone(),
            backend,
            mode: default_mode,
            effort: default_effort,
            session_id: None,
        };
        self.model.panes.insert(pane_id, agent_desc);

        let bridge = self.browser_bridge_for_pane(pane_id);
        let app_bridge = self.app_bridge.clone();
        let view = cx.new(|cx| {
            let mut v = AgentView::new(
                pane_id,
                cwd,
                backend,
                default_mode,
                default_effort,
                None,
                window,
                cx,
            );
            if let Some(b) = bridge {
                v.set_browser_bridge(b);
            }
            if let Some(ab) = app_bridge {
                v.set_app_bridge(ab);
            }
            v
        });
        let view_sub = cx.subscribe_in(&view, window, Self::on_agent_view_event);

        if let Some(prompt) = initial_prompt {
            view.update(cx, |agent, cx| agent.send_initial_prompt(prompt, cx));
        }

        self.agent_pane_updated_ms.insert(pane_id, now_unix_ms());
        self.pane_surfaces.insert(pane_id, PaneSurface::Agent(view));
        self.pane_subscriptions.insert(pane_id, vec![view_sub]);
        self.model.focus_pane(pane_id);
        self.focus_active_terminal(window, cx);
        self.sync_all_inbox_views(cx);
        self.schedule_persist(cx);
    }

    fn switch_agent_pane_to_terminal(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback_cwd = self
            .model
            .panes
            .get(&pane_id)
            .map(|p| p.cwd().to_path_buf())
            .unwrap_or_else(|| self.model.focused_pane_cwd());

        self.pane_subscriptions.remove(&pane_id);
        if let Some(PaneSurface::Agent(agent_view)) = self.pane_surfaces.remove(&pane_id) {
            agent_view.read(cx).flush_history();
            agent_view.read(cx).stop();
        }

        if let Some(stashed) = self.stashed_terminals.remove(&pane_id) {
            self.model.panes.insert(pane_id, stashed.descriptor);
            self.pane_sessions.insert(pane_id, stashed.session);
            self.pane_surfaces
                .insert(pane_id, PaneSurface::Terminal(stashed.view));
            self.pane_subscriptions
                .insert(pane_id, stashed.subscriptions);
        } else {
            self.model
                .panes
                .insert(pane_id, PaneDescriptor::terminal(fallback_cwd));
            self.ensure_pane_spawned(pane_id, window, cx);
        }

        self.model.focus_pane(pane_id);
        self.focus_active_terminal(window, cx);
        self.schedule_persist(cx);
    }

    fn on_terminal_view_event(
        &mut self,
        _view: &Entity<TerminalView>,
        event: &TerminalViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            TerminalViewEvent::Restarted(pane_id) => {
                self.activity.clear_exited(*pane_id);
                cx.notify();
            }
            TerminalViewEvent::LaunchAgent {
                pane_id,
                backend,
                initial_prompt,
            } => {
                self.transform_pane_to_agent(
                    *pane_id,
                    *backend,
                    initial_prompt.clone(),
                    window,
                    cx,
                );
            }
            TerminalViewEvent::OpenUrl(url) => {
                self.open_browser_pane(Some(url.clone()), window, cx);
            }
            TerminalViewEvent::OpenFileAtLine { path, line } => {
                self.open_file_in_code_editor(path.clone(), Some(*line), window, cx);
            }
        }
    }

    fn refresh_live_chats(&self, cx: &mut Context<Self>) {
        let agents = || self.pane_surfaces.values().chain(self.primary_view_surfaces.values())
            .filter_map(|surface| match surface {
                PaneSurface::Agent(agent) => Some(agent),
                _ => None,
            });
        if !agents().any(|v| v.read(cx).history_visible()) {
            return;
        }
        let mut rows: Vec<_> = agents().filter_map(|v| v.read(cx).live_history_row()).collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.updated_ms));
        for view in agents() {
            if view.read(cx).history_visible() {
                view.update(cx, |agent, cx| agent.set_live_history(rows.clone(), cx));
            }
        }
    }

    fn on_agent_view_event(
        &mut self,
        view: &Entity<AgentView>,
        event: &AgentViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AgentViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            AgentViewEvent::RefreshLiveChats => self.refresh_live_chats(cx),
            AgentViewEvent::OpenChat { cwd, backend, mode, effort, session_id } => {
                if let Some(id) = session_id {
                    // The disk snapshot can lag a live turn. Focus its owner, never replay it.
                    let owner = self.pane_surfaces.values().chain(self.primary_view_surfaces.values())
                        .find_map(|surface| match surface {
                            PaneSurface::Agent(agent) if agent.read(cx).owns_chat(id) => Some(agent.read(cx).pane_id),
                            _ => None,
                        })
                        .or_else(|| find_saved_chat(&self.model, id));
                    if let Some(pane_id) = owner {
                        if let Some(space) = self.find_primary_agent_space(pane_id, cx) {
                            self.model.select_space(space);
                            self.open_primary_view_non_toggling(PrimaryViewKind::Agent, window, cx);
                        } else {
                            self.jump_to_pane(pane_id, window, cx);
                        }
                        return;
                    }
                }
                let desc = PaneDescriptor::Agent {
                    cwd: cwd.clone(), backend: *backend, mode: *mode, effort: *effort,
                    session_id: session_id.clone(),
                };
                let space = self.model.active_space_id;
                if let Some((_, pane)) = self.model.create_tab_with_pane(space, desc) {
                    self.jump_to_pane(pane, window, cx);
                }
            }
            AgentViewEvent::OpenDiff(repo_root) => {
                self.open_diff_pane(repo_root.clone(), window, cx);
            }
            AgentViewEvent::OpenScm(repo_root) => {
                self.open_scm_pane(repo_root.clone(), window, cx);
            }
            AgentViewEvent::OpenBrowser(url) => {
                let emitter_pane_id = view.read(cx).pane_id;
                self.open_browser_pane_for_pane(
                    Some(emitter_pane_id),
                    url.clone(),
                    true,
                    window,
                    cx,
                );
            }
            AgentViewEvent::OpenFile(path) => {
                self.open_file_in_code_editor(path.clone(), None, window, cx);
            }
            AgentViewEvent::UpdateAgentConfig(cfg) => {
                let next_cfg = (**cfg).clone();
                self.mutate_settings(
                    |s| {
                        let prev_cfg = s.agent_config.clone();
                        let appearance_changed =
                            prev_cfg.pi.appearance != next_cfg.pi.appearance;
                        s.agent_config = next_cfg.clone();
                        if appearance_changed {
                            s.agent_surface
                                .apply_from_pi_appearance(&s.agent_config.pi.appearance);
                        }
                        if prev_cfg.pi.hide_thinking_block != next_cfg.pi.hide_thinking_block
                            || prev_cfg.pi.model.expand_thinking_blocks
                                != next_cfg.pi.model.expand_thinking_blocks
                            || prev_cfg.thinking_visibility != next_cfg.thinking_visibility
                        {
                            let hide = next_cfg.pi.hide_thinking_block
                                || next_cfg.thinking_visibility
                                    == term_core::ThinkingVisibility::Hidden;
                            let expand = !hide
                                && (next_cfg.pi.model.expand_thinking_blocks
                                    || next_cfg.thinking_visibility
                                        == term_core::ThinkingVisibility::Expanded);
                            s.agent_surface.thinking_style = if hide {
                                term_core::AgentThinkingStyle::Hidden
                            } else if expand {
                                term_core::AgentThinkingStyle::Expanded
                            } else {
                                term_core::AgentThinkingStyle::TernNarrative
                            };
                        }
                        if prev_cfg.pi.model.omit_thinking_summaries
                            != next_cfg.pi.model.omit_thinking_summaries
                        {
                            s.agent_surface.omit_thinking_summaries =
                                next_cfg.pi.model.omit_thinking_summaries;
                        }
                        if prev_cfg.show_context_hud != next_cfg.show_context_hud {
                            s.agent_surface.segments.show_context_meter = next_cfg.show_context_hud;
                        }
                        if prev_cfg.show_token_cost != next_cfg.show_token_cost {
                            s.agent_surface.segments.show_cost_pill = next_cfg.show_token_cost;
                        }
                        if prev_cfg.compact_transcript != next_cfg.compact_transcript {
                            s.agent_surface.density = if next_cfg.compact_transcript {
                                term_core::AgentLayoutDensity::Compact
                            } else {
                                term_core::AgentLayoutDensity::Balanced
                            };
                        }
                        let _ = term_core::write_emu_settings_overlay(&s.agent_config.pi);
                    },
                    cx,
                );
                self.sync_settings_inputs_from_app(cx);
            }
            AgentViewEvent::UpdateAgentSurface(surface) => {
                let next_surface = surface.clone().sanitized();
                self.mutate_settings(
                    |s| {
                        s.agent_surface = next_surface.clone();
                        s.agent_surface
                            .sync_to_pi_appearance(&mut s.agent_config.pi.appearance);
                        match next_surface.thinking_style {
                            term_core::AgentThinkingStyle::Hidden => {
                                s.agent_config.pi.hide_thinking_block = true;
                                s.agent_config.pi.model.expand_thinking_blocks = false;
                                s.agent_config.thinking_visibility =
                                    term_core::ThinkingVisibility::Hidden;
                            }
                            term_core::AgentThinkingStyle::Expanded => {
                                s.agent_config.pi.hide_thinking_block = false;
                                s.agent_config.pi.model.expand_thinking_blocks = true;
                                s.agent_config.thinking_visibility =
                                    term_core::ThinkingVisibility::Expanded;
                            }
                            _ => {
                                s.agent_config.pi.hide_thinking_block = false;
                                s.agent_config.pi.model.expand_thinking_blocks = false;
                                s.agent_config.thinking_visibility =
                                    term_core::ThinkingVisibility::Collapsed;
                            }
                        }
                        s.agent_config.pi.model.omit_thinking_summaries =
                            next_surface.omit_thinking_summaries;
                        s.agent_config.show_context_hud =
                            next_surface.segments.show_context_meter;
                        s.agent_config.show_token_cost = next_surface.segments.show_cost_pill;
                        s.agent_config.compact_transcript =
                            next_surface.density == term_core::AgentLayoutDensity::Compact;
                        s.agent_config.sanitize();
                        let _ = term_core::write_emu_settings_overlay(&s.agent_config.pi);
                    },
                    cx,
                );
                self.sync_settings_inputs_from_app(cx);
            }
            AgentViewEvent::OpenSettings(category) => {
                if !matches!(self.overlay, OverlayKind::Settings) {
                    self.toggle_settings(window, cx);
                }
                self.select_settings_category(SettingsCategory::Emu(*category), window, cx);
            }
            AgentViewEvent::SwitchToTerminal(pane_id) => {
                self.switch_agent_pane_to_terminal(*pane_id, window, cx);
            }
            AgentViewEvent::RunInTerminal { label, command } => {
                self.run_quick_task_in_terminal(
                    QuickTask {
                        id: format!("agent-login-{}", now_unix_ms()),
                        label: label.clone(),
                        command: command.clone(),
                        source: "emu".to_string(),
                    },
                    window,
                    cx,
                );
            }
            AgentViewEvent::StateChanged {
                pane_id,
                backend,
                mode,
                effort,
                session_id,
                running,
            } => {
                if let Some(PaneDescriptor::Agent {
                    backend: desc_backend,
                    mode: desc_mode,
                    effort: desc_effort,
                    session_id: desc_session_id,
                    ..
                }) = self.model.panes.get_mut(pane_id)
                {
                    *desc_backend = *backend;
                    *desc_mode = *mode;
                    *desc_effort = *effort;
                    *desc_session_id = session_id.clone();
                }
                let now_ms = now_unix_ms();
                self.agent_pane_updated_ms.insert(*pane_id, now_ms);
                if *running {
                    self.agent_pane_was_running.insert(*pane_id);
                    self.activity.mark_output(*pane_id, now_ms);
                } else {
                    if self.agent_pane_was_running.remove(pane_id) {
                        let space_id = self.model.find_pane_location(*pane_id).map(|loc| loc.0);
                        let space_name = space_id
                            .and_then(|sid| self.model.space(sid))
                            .map(|s| s.name.clone())
                            .unwrap_or_default();
                        let body = if space_name.is_empty() {
                            format!("{} finished its turn.", backend.display_name())
                        } else {
                            format!(
                                "{} finished its turn in space **{space_name}**.",
                                backend.display_name()
                            )
                        };
                        self.push_inbox_notification(
                            InboxNotificationEntry {
                                id: format!("agent-done-{}-{}", pane_id.0, now_ms),
                                title: format!("{} completed", backend.display_name()),
                                body,
                                category: "Agent".to_string(),
                                is_error: false,
                                is_automation: false,
                                pane_id: Some(*pane_id),
                                space_id,
                                timestamp_ms: now_ms,
                            },
                            cx,
                        );
                    }
                    // Automatically advance linked InProgress Kanban tasks to Review when agent completes
                    let mut advanced_tasks: Vec<(SpaceId, term_core::KanbanTask)> = Vec::new();
                    for space in &mut self.model.spaces {
                        for task in &mut space.tasks {
                            if task.linked_pane_id == Some(*pane_id)
                                && task.column == TaskColumn::InProgress
                            {
                                task.column = TaskColumn::Review;
                                task.touch();
                                advanced_tasks.push((space.id, task.clone()));
                            }
                        }
                    }
                    if !advanced_tasks.is_empty() {
                        self.sync_all_kanban_views(None, cx);
                        for (sid, advanced_task) in advanced_tasks {
                            self.push_advanced_task_column_remote(
                                sid,
                                advanced_task,
                                TaskColumn::Review,
                                cx,
                            );
                        }
                    }
                }
                for surface in self
                    .pane_surfaces
                    .values()
                    .chain(self.primary_view_surfaces.values())
                {
                    if let PaneSurface::Kanban(kanban) = surface {
                        kanban.update(cx, |view, cx| view.set_pane_running(*pane_id, *running, cx));
                    }
                }
                if !*running {
                    self.refresh_titlebar_diff_stats(cx);
                }
                self.refresh_live_chats(cx);
                self.sync_all_inbox_views(cx);
                self.schedule_persist(cx);
                cx.notify();
            }
        }
    }

    fn on_diff_view_event(
        &mut self,
        _view: &Entity<DiffView>,
        event: &DiffViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DiffViewEvent::FileRail(visible) => {
                self.mutate_settings(|s| s.diff_file_rail = Some(*visible), cx);
            }
            DiffViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            DiffViewEvent::SendReviewComment { cwd, prompt } => {
                let backend = self.default_agent_backend(cx);
                let _ = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
            }
            DiffViewEvent::OpenInEditor { path, line } => {
                self.open_file_in_code_editor(path.clone(), *line, window, cx);
            }
        }
    }

    pub(crate) fn set_hidden_files(&mut self, root: &std::path::Path, show: bool, cx: &mut Context<Self>) {
        self.mutate_settings(|s| {
            if show {
                s.show_hidden_roots.insert(root.to_owned());
            } else {
                s.show_hidden_roots.remove(root);
            }
        }, cx);
    }

    fn on_file_explorer_event(
        &mut self,
        _view: &Entity<FileExplorerView>,
        event: &FileExplorerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FileExplorerEvent::SetHiddenFiles(root, show) => self.set_hidden_files(root, *show, cx),
            FileExplorerEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            FileExplorerEvent::AskAgentAboutFile { cwd, prompt } => {
                let backend = self.default_agent_backend(cx);
                self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
            }
            FileExplorerEvent::OpenTerminalInDir(dir) => {
                if let Some(new_pane) = self
                    .model
                    .split_active_pane(SplitAxis::Horizontal, Some(dir.clone()))
                {
                    self.ensure_pane_spawned(new_pane, window, cx);
                    self.focus_active_terminal(window, cx);
                    self.schedule_persist(cx);
                }
            }
            FileExplorerEvent::OpenInEditor(path) => {
                self.open_file_in_code_editor(path.clone(), None, window, cx);
            }
        }
    }

    fn on_worktree_event(
        &mut self,
        event: &WorktreeViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorktreeViewEvent::Inspect(_) => {}
            WorktreeViewEvent::ReviewCheckout(checkout) => {
                self.open_git_preview(checkout.path.clone(), None, Some(checkout.clone()), window, cx);
            }
            WorktreeViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            WorktreeViewEvent::OpenSpace { path, name } => {
                self.active_primary_view = None;
                self.maximized_pane = None;
                self.confirming_delete_space = None;
                if let Some(existing) = self.model.spaces.iter().find(|s| s.root_dir == *path) {
                    let space_id = existing.id;
                    self.model.select_space(space_id);
                    self.focus_active_terminal(window, cx);
                    self.refresh_titlebar_diff_stats(cx);
                    self.schedule_persist(cx);
                } else {
                    let (_, _, pane_id) =
                        self.model.create_space(name.clone(), path.clone(), None);
                    self.ensure_pane_spawned(pane_id, window, cx);
                    self.focus_active_terminal(window, cx);
                    self.refresh_titlebar_diff_stats(cx);
                    self.schedule_persist(cx);
                }
            }
            WorktreeViewEvent::LaunchAgentInDir(dir) => {
                let backend = self.default_agent_backend(cx);
                self.spawn_agent_pane_with_prompt(
                    backend,
                    dir.clone(),
                    None,
                    window,
                    cx,
                );
            }
            WorktreeViewEvent::OpenDiffInDir(dir) => {
                self.open_git_preview(dir.clone(), None, None, window, cx);
            }
        }
    }

    pub(crate) fn open_kanban_task(
        &mut self,
        space_id: Option<SpaceId>,
        task_id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = space_id
            .and_then(|id| self.model.space(id))
            .filter(|s| s.tasks.iter().any(|t| t.id == task_id))
            .or_else(|| self.model.spaces.iter().find(|s| s.tasks.iter().any(|t| t.id == task_id)))
        else {
            self.sync_all_inbox_views(cx);
            return;
        };
        let sid = space.id;
        if sid != self.model.active_space_id {
            self.model.select_space(sid);
        }
        self.open_primary_view_non_toggling(PrimaryViewKind::Kanban, window, cx);
        self.sync_all_kanban_views(None, cx);
        if let Some(PaneSurface::Kanban(board)) =
            self.primary_view_surfaces.get(&(sid, PrimaryViewKind::Kanban))
        {
            board.update(cx, |kb, cx| kb.open_task_detail(task_id, cx));
        }
    }

    fn on_kanban_event(
        &mut self,
        view: &Entity<KanbanView>,
        event: &KanbanViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kanban_pane_id = view.read(cx).pane_id;
        let view_entity_id = view.entity_id();
        let target_space_id = self
            .primary_view_surfaces
            .iter()
            .find_map(|((sid, kind), surf)| match (kind, surf) {
                (PrimaryViewKind::Kanban, PaneSurface::Kanban(v))
                    if v.entity_id() == view_entity_id =>
                {
                    Some(*sid)
                }
                _ => None,
            })
            .or_else(|| self.model.find_pane_location(kanban_pane_id).map(|(sid, _)| sid))
            .unwrap_or(self.model.active_space_id);

        match event {
            KanbanViewEvent::SaveViewDefaults(defaults) => {
                self.mutate_settings(|s| {
                    if let Some(value) = defaults {
                        s.kanban_views.insert(target_space_id, *value);
                    } else {
                        s.kanban_views.remove(&target_space_id);
                    }
                }, cx);
            }
            KanbanViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            KanbanViewEvent::TasksChanged(tasks) => {
                if let Some(space) = self
                    .model
                    .spaces
                    .iter_mut()
                    .find(|s| s.id == target_space_id)
                {
                    space.tasks = tasks.clone();
                }
                self.sync_all_kanban_views(Some(view_entity_id), cx);
                self.schedule_persist(cx);
            }
            KanbanViewEvent::SyncConfigChanged(sync_cfg) => {
                if let Some(space) = self
                    .model
                    .spaces
                    .iter_mut()
                    .find(|s| s.id == target_space_id)
                {
                    space.kanban_sync = (**sync_cfg).clone();
                }
                self.sync_kanban_configs_for_space(target_space_id, Some(view_entity_id), cx);
                self.schedule_persist(cx);
            }
            KanbanViewEvent::DispatchTaskToAgent {
                task_id,
                backend,
                prompt,
            } => {
                self.active_primary_view = None;
                self.maximized_pane = None;
                let cwd = self
                    .model
                    .spaces
                    .iter()
                    .find(|s| s.id == target_space_id)
                    .map(|s| s.root_dir.clone())
                    .unwrap_or_else(|| self.model.focused_pane_cwd());

                if let Some(agent_pane_id) = self.spawn_agent_pane_with_prompt(
                    *backend,
                    cwd,
                    Some(prompt.clone()),
                    window,
                    cx,
                ) {
                    if let Some(space) = self
                        .model
                        .spaces
                        .iter_mut()
                        .find(|s| s.id == target_space_id)
                        && let Some(task) = space.tasks.iter_mut().find(|t| t.id == *task_id)
                    {
                        task.linked_pane_id = Some(agent_pane_id);
                        task.linked_backend = Some(*backend);
                        task.column = TaskColumn::InProgress;
                        task.touch();
                    }
                    self.sync_all_kanban_views(None, cx);
                    self.schedule_persist(cx);
                }
            }
            KanbanViewEvent::SolveTicketInWorktree {
                task_id,
                branch_slug,
                backend,
                prompt,
            } => {
                let task_id = *task_id;
                if !self.kanban_worktree_inflight.insert(task_id) {
                    return;
                }
                let base_repo = self
                    .model
                    .spaces
                    .iter()
                    .find(|s| s.id == target_space_id)
                    .and_then(|s| s.git.as_ref().map(|g| g.repo_root.clone()))
                    .unwrap_or_else(|| self.model.focused_pane_cwd());

                let wt_dir_name = format!(
                    "{}-{}",
                    base_repo
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("repo"),
                    branch_slug.replace('/', "-")
                );
                let wt_target = base_repo
                    .parent()
                    .unwrap_or(base_repo.as_path())
                    .join(wt_dir_name);
                let branch_for_bg = branch_slug.clone();
                let branch_for_err = branch_slug.clone();
                let base_for_bg = base_repo.clone();
                let target_for_bg = wt_target.clone();
                let backend = *backend;
                let prompt = prompt.clone();

                cx.spawn_in(window, async move |this, cx| {
                    let wt_result: Result<PathBuf, String> = cx
                        .background_spawn(async move {
                            create_git_worktree(&base_for_bg, &branch_for_bg, &target_for_bg)
                                .map(|_| target_for_bg)
                                .map_err(|err| err.to_string())
                        })
                        .await;

                    let _ = this.update_in(cx, |ws, window, cx| {
                        ws.kanban_worktree_inflight.remove(&task_id);
                        match wt_result {
                            Ok(work_dir) => {
                                if !ws.model.spaces.iter().any(|s| s.id == target_space_id) {
                                    cx.notify();
                                    return;
                                }
                                if ws.model.active_space_id != target_space_id {
                                    ws.model.select_space(target_space_id);
                                }
                                ws.active_primary_view = None;
                                ws.maximized_pane = None;
                                if let Some(agent_pane_id) = ws.spawn_agent_pane_with_prompt(
                                    backend,
                                    work_dir.clone(),
                                    Some(prompt),
                                    window,
                                    cx,
                                ) {
                                    if let Some(space) = ws
                                        .model
                                        .spaces
                                        .iter_mut()
                                        .find(|s| s.id == target_space_id)
                                        && let Some(task) =
                                            space.tasks.iter_mut().find(|t| t.id == task_id)
                                    {
                                        task.linked_pane_id = Some(agent_pane_id);
                                        task.linked_backend = Some(backend);
                                        task.column = TaskColumn::InProgress;
                                        task.touch();
                                    }
                                    ws.open_diff_pane(work_dir, window, cx);
                                    ws.sync_all_kanban_views(None, cx);
                                    ws.schedule_persist(cx);
                                }
                            }
                            Err(err) => {
                                let msg = format!(
                                    "Failed to create git worktree '{branch_for_err}': {err}"
                                );
                                ws.notify_kanban_warning_for_space(
                                    target_space_id,
                                    msg.clone(),
                                    cx,
                                );
                                let location = ws.model.find_pane_location(kanban_pane_id);
                                let err_ts = now_unix_ms();
                                ws.activity.mark_attention(
                                    kanban_pane_id,
                                    Some(target_space_id),
                                    location.map(|loc| loc.1),
                                    Some("Git Worktree Failed".to_string()),
                                    msg.clone(),
                                    err_ts,
                                    false,
                                );
                                ws.push_inbox_notification(
                                    InboxNotificationEntry {
                                        id: format!("worktree-err-{}-{}", kanban_pane_id.0, err_ts),
                                        title: "Git Worktree Failed".to_string(),
                                        body: msg,
                                        category: "Notification".to_string(),
                                        is_error: true,
                                        is_automation: false,
                                        pane_id: Some(kanban_pane_id),
                                        space_id: Some(target_space_id),
                                        timestamp_ms: err_ts,
                                    },
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            KanbanViewEvent::FocusLinkedPane(linked_pane_id) => {
                if self.model.find_pane_location(*linked_pane_id).is_some() {
                    self.jump_to_pane(*linked_pane_id, window, cx);
                } else {
                    self.notify_kanban_warning_for_space(
                        target_space_id,
                        "Agent pane closed. Re-dispatch the task to start a new session.".into(),
                        cx,
                    );
                }
            }
            KanbanViewEvent::OpenDiff => {
                self.open_inspector_non_toggling(InspectorKind::Diff, window, cx);
            }
        }
    }

    fn on_design_event(
        &mut self,
        view: &Entity<DesignStudioView>,
        event: &DesignViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DesignViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            DesignViewEvent::AskAgent { cwd, prompt, custom_request } => {
                // Saving a draft can outlive the active space. Never launch an
                // agent in another space or steal focus back from the user.
                let pane = view.read(cx).pane_id;
                let active = self.model.active_space_id;
                let in_active_space = self.model.find_pane_location(pane).is_some_and(|(sid, _)| sid == active)
                    || matches!(self.primary_view_surfaces.get(&(active, PrimaryViewKind::DesignStudio)),
                        Some(PaneSurface::DesignStudio(studio)) if studio == view);
                if !in_active_space {
                    view.update(cx, |studio, cx| studio.agent_launch_cancelled(cx));
                    return;
                }
                self.active_primary_view = None;
                let backend = self.default_agent_backend(cx);
                let launched = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
                view.update(cx, |studio, cx| {
                    if launched.is_some() {
                        studio.agent_launched(custom_request, cx);
                    } else {
                        studio.agent_launch_cancelled(cx);
                    }
                });
            }
        }
    }

    fn on_whiteboard_event(
        &mut self,
        _view: &Entity<WhiteboardView>,
        event: &WhiteboardViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WhiteboardViewEvent::ToolLock(path, locked) => {
                self.mutate_settings(|s| {
                    s.whiteboard_lock_by_path.insert(path.clone(), *locked);
                }, cx);
            }
            WhiteboardViewEvent::OpenFile(path) => {
                self.open_file_in_code_editor(path.clone(), None, window, cx);
            }
            WhiteboardViewEvent::StatusNotice(msg) => {
                tracing::info!(target: "term_app::whiteboard", "{}", msg);
                cx.notify();
            }
        }
    }

    fn on_api_client_event(
        &mut self,
        _view: &Entity<ApiClientView>,
        event: &ApiClientViewEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ApiClientViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                if self.model.focus_pane(*pane_id) {
                    self.activity.mark_focused(*pane_id);
                    self.sync_active_pane_flags(cx);
                }
                cx.notify();
            }
            ApiClientViewEvent::TitleChanged { pane_id, title } => {
                tracing::trace!(target: "term_app::api_client", ?pane_id, %title, "API Client title changed");
                cx.notify();
            }
        }
    }

    fn on_db_client_event(
        &mut self,
        _view: &Entity<DbClientView>,
        event: &DbClientViewEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DbClientViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                if self.model.focus_pane(*pane_id) {
                    self.activity.mark_focused(*pane_id);
                    self.sync_active_pane_flags(cx);
                }
                cx.notify();
            }
            DbClientViewEvent::TitleChanged { pane_id, title } => {
                tracing::trace!(target: "term_app::db_client", ?pane_id, %title, "DB Client title changed");
                cx.notify();
            }
        }
    }

    fn on_markdown_event(
        &mut self,
        _view: &Entity<MarkdownEditorView>,
        event: &MarkdownViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MarkdownViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            MarkdownViewEvent::SendToAgent { cwd, prompt } => {
                self.active_primary_view = None;
                let backend = self.default_agent_backend(cx);
                let _ = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
            }
        }
    }

    fn on_browser_event(
        &mut self,
        _view: &Entity<BrowserView>,
        event: &BrowserViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BrowserViewEvent::SetBookmarksBar(show) => {
                self.mutate_settings(|s| s.browser_bookmarks_bar = Some(*show), cx);
            }
            BrowserViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            BrowserViewEvent::AskAgentWithBrowser { cwd, prompt } => {
                let backend = self.default_agent_backend(cx);
                let _ = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
            }
        }
    }

    fn on_scm_event(
        &mut self,
        _view: &Entity<ScmView>,
        event: &ScmViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ScmViewEvent::UntrackedCollapsed(root, collapsed) => {
                self.mutate_settings(|s| {
                    s.scm_untracked_by_root.insert(root.clone(), *collapsed);
                }, cx);
            }
            ScmViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            ScmViewEvent::Worktree(event) => self.on_worktree_event(event, window, cx),
            ScmViewEvent::OpenDiff(repo_root) => {
                self.open_git_preview(repo_root.clone(), None, None, window, cx);
            }
            ScmViewEvent::OpenFileDiff {
                repo_root,
                file_path,
                staged,
            } => {
                self.open_git_preview(
                    repo_root.clone(),
                    Some((file_path.clone(), *staged)),
                    None,
                    window,
                    cx,
                );
            }
            ScmViewEvent::StatusChanged => {
                self.refresh_titlebar_diff_stats(cx);
            }
        }
    }

    fn open_git_preview(
        &mut self,
        repo_root: PathBuf,
        file: Option<(String, bool)>,
        checkout: Option<term_core::checkout::Checkout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.renaming_tab = None;
        self.overlay = OverlayKind::None;

        // Only replace a preview created by Git. Leave independent reviews and drafts open.
        let mut replace = None;
        if let Some(tab) = self.model.active_tab() {
            for pid in tab.pane_ids() {
                let Some(PaneSurface::Diff(view)) = self.pane_surfaces.get(&pid) else {
                    continue;
                };
                if !view.read(cx).can_preview() {
                    continue;
                }
                if view.read(cx).repo_root == repo_root {
                    view.update(cx, |dv, cx| dv.preview(file, checkout, cx));
                    self.model.focus_pane(pid);
                    self.activity.mark_focused(pid);
                    self.sync_active_pane_flags(cx);
                    self.focus_active_terminal(window, cx);
                    cx.notify();
                    return;
                }
                if view.read(cx).git_preview {
                    replace = Some(pid);
                }
            }
        }

        // Keep SCM visible on the right by splitting a non-inspector main pane when available.
        if replace.is_none() && let Some(main_pid) = self.model.active_tab().and_then(|tab| {
            tab.pane_ids().into_iter().find(|pid| {
                self.model
                    .panes
                    .get(pid)
                    .is_some_and(|desc| InspectorKind::from_descriptor(desc).is_none())
            })
        }) {
            self.model.focus_pane(main_pid);
        }

        let desc = PaneDescriptor::diff_view(repo_root);
        let next = if let Some(pid) = replace {
            let new_id = self.model.replace_pane_descriptor(pid, desc);
            if new_id.is_some() {
                self.drop_panes(&[pid], cx);
            }
            new_id
        } else {
            self.model.split_active_pane_with(SplitAxis::Horizontal, desc)
        };
        if let Some(new_pane) = next {
            self.model.focus_pane(new_pane);
            self.ensure_pane_spawned(new_pane, window, cx);
            if let Some(PaneSurface::Diff(diff_view)) = self.pane_surfaces.get(&new_pane).cloned() {
                diff_view.update(cx, |dv, cx| {
                    dv.git_preview = true;
                    if file.is_some() || checkout.is_some() {
                        dv.preview(file, checkout, cx);
                    }
                });
            }
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn refresh_titlebar_diff_stats(&mut self, cx: &mut Context<Self>) {
        let Some(repo_root) = self
            .model
            .active_space()
            .and_then(|s| s.git.as_ref())
            .map(|g| g.repo_root.clone())
        else {
            self._titlebar_diff_task = None;
            self.titlebar_diff_stats = None;
            return;
        };
        self._titlebar_diff_task = Some(cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { collect_scm_status(&repo_root) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.titlebar_diff_stats =
                    if status.total_additions > 0 || status.total_deletions > 0 {
                        Some((status.total_additions, status.total_deletions))
                    } else {
                        None
                    };
                cx.notify();
            });
        }));
    }

    fn on_code_editor_event(
        &mut self,
        _view: &Entity<CodeEditorView>,
        event: &CodeEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CodeEditorEvent::SetHiddenFiles(root, show) => self.set_hidden_files(root, *show, cx),
            CodeEditorEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            CodeEditorEvent::AskAgentAboutFile { cwd, prompt } => {
                let backend = self.default_agent_backend(cx);
                let _ = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
            }
            CodeEditorEvent::OpenInDbClient(path) => {
                self.open_sqlite_in_db_client(path.clone(), window, cx);
            }
            CodeEditorEvent::OpenTerminalInDir(dir) => {
                if let Some(new_pane) = self
                    .model
                    .split_active_pane(SplitAxis::Horizontal, Some(dir.clone()))
                {
                    self.ensure_pane_spawned(new_pane, window, cx);
                    self.focus_active_terminal(window, cx);
                    self.schedule_persist(cx);
                }
            }
        }
    }

    fn on_project_search_event(
        &mut self,
        _view: &Entity<ProjectSearchView>,
        event: &ProjectSearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectSearchEvent::SaveExclusions(root, value) => {
                self.mutate_settings(|s| {
                    if let Some(patterns) = value {
                        s.search_exclusions.insert(root.clone(), patterns.clone());
                    } else {
                        s.search_exclusions.remove(root);
                    }
                }, cx);
            }
            ProjectSearchEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            ProjectSearchEvent::OpenFileAtLine { path, line } => {
                self.open_file_in_code_editor(path.clone(), Some(*line), window, cx);
            }
        }
    }

    fn on_inbox_event(
        &mut self,
        view: &Entity<InboxView>,
        event: &InboxViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view_entity_id = view.entity_id();
        let inbox_pane_id = view.read(cx).pane_id;
        let inbox_space_id = self
            .primary_view_surfaces
            .iter()
            .find_map(|((sid, kind), surf)| match (kind, surf) {
                (PrimaryViewKind::Inbox, PaneSurface::Inbox(v))
                    if v.entity_id() == view_entity_id =>
                {
                    Some(*sid)
                }
                _ => None,
            })
            .or_else(|| self.model.find_pane_location(inbox_pane_id).map(|(sid, _)| sid))
            .unwrap_or(self.model.active_space_id);

        match event {
            InboxViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            InboxViewEvent::OpenSettings => {
                if !matches!(self.overlay, OverlayKind::Settings) {
                    self.toggle_settings(window, cx);
                }
                self.select_settings_category(SettingsCategory::Inbox, window, cx);
            }
            InboxViewEvent::DispatchToAgent { cwd, prompt } => {
                self.active_primary_view = None;
                let backend = self.default_agent_backend(cx);
                let _ = self.spawn_agent_pane_with_prompt(
                    backend,
                    cwd.clone(),
                    Some(prompt.clone()),
                    window,
                    cx,
                );
                self.sync_all_inbox_views(cx);
            }
            InboxViewEvent::FocusPane { space_id, pane_id } => {
                self.active_primary_view = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                if self.model.find_pane_location(*pane_id).is_some() {
                    self.jump_to_pane(*pane_id, window, cx);
                } else if let Some(sid) = space_id {
                    self.model.select_space(*sid);
                    self.focus_active_terminal(window, cx);
                    self.schedule_persist(cx);
                }
                self.sync_all_inbox_views(cx);
                cx.notify();
            }
            InboxViewEvent::OpenKanbanTask { space_id, task_id } => {
                self.open_kanban_task(*space_id, *task_id, window, cx);
            }
            InboxViewEvent::QuickAddTodo { title } => {
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    return;
                }
                let target_sid = if self.model.space(inbox_space_id).is_some() {
                    inbox_space_id
                } else {
                    self.model.active_space_id
                };
                if let Some(space) = self.model.space_mut(target_sid) {
                    space.tasks.push(KanbanTask::new(trimmed, ""));
                }
                self.sync_all_kanban_views(None, cx);
                self.schedule_persist(cx);
                cx.notify();
            }
            InboxViewEvent::ToggleTaskComplete { space_id, task_id } => {
                let mut updated: Option<(SpaceId, KanbanTask, TaskColumn)> = None;
                if let Some(sid) = space_id
                    && let Some(space) = self.model.spaces.iter_mut().find(|s| s.id == *sid)
                    && let Some(task) = space.tasks.iter_mut().find(|t| t.id == *task_id)
                {
                    let next_col = if task.column == TaskColumn::Done {
                        TaskColumn::Todo
                    } else {
                        TaskColumn::Done
                    };
                    task.column = next_col;
                    task.touch();
                    updated = Some((*sid, task.clone(), next_col));
                }
                if updated.is_none() {
                    for space in &mut self.model.spaces {
                        if let Some(task) = space.tasks.iter_mut().find(|t| t.id == *task_id) {
                            let next_col = if task.column == TaskColumn::Done {
                                TaskColumn::Todo
                            } else {
                                TaskColumn::Done
                            };
                            task.column = next_col;
                            task.touch();
                            updated = Some((space.id, task.clone(), next_col));
                            break;
                        }
                    }
                }
                if let Some((sid, task, next_col)) = updated {
                    self.sync_all_kanban_views(None, cx);
                    self.push_advanced_task_column_remote(sid, task, next_col, cx);
                    self.schedule_persist(cx);
                    cx.notify();
                }
            }
            InboxViewEvent::ClearNotifications => {
                self.inbox_notifications.clear();
                self.activity.clear_notifications();
                self.sync_all_inbox_views(cx);
                cx.notify();
            }
            InboxViewEvent::RefreshRequested => {
                self.sync_all_inbox_views(cx);
            }
        }
    }

    fn on_automations_event(
        &mut self,
        view: &Entity<AutomationsView>,
        event: &AutomationsViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AutomationsViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
            AutomationsViewEvent::OpenSettings => {
                if !matches!(self.overlay, OverlayKind::Settings) {
                    self.toggle_settings(window, cx);
                }
                self.select_settings_category(SettingsCategory::Automations, window, cx);
            }
            AutomationsViewEvent::RunAutomation { rule_id, scheduled } => {
                let automation = view.read(cx);
                let Some(rule) = automation.rule(*rule_id) else {
                    return;
                };
                let name = rule.name.clone();
                let backend = rule.backend;
                let cwd = automation.root_dir.clone();
                let prompt = rule.prompt.clone();
                let previous_view = self.active_primary_view.take();
                let spawned = self
                    .spawn_agent_pane_with_prompt(backend, cwd, Some(prompt), window, cx)
                    .filter(|id| matches!(self.pane_surfaces.get(id), Some(PaneSurface::Agent(_))));
                if spawned.is_none() {
                    self.active_primary_view = previous_view;
                }
                view.update(cx, |view, cx| {
                    view.finish_launch(*rule_id, *scheduled, spawned.is_some(), cx);
                });
                if spawned.is_some() && !cx.global::<AppThemeState>().settings.automation_notify_on_launch {
                    return;
                }
                let (title, body) = if spawned.is_some() {
                    (format!("Automation launched: {name}"), format!("Dispatched to {}.", backend.display_name()))
                } else {
                    (format!("Automation launch failed: {name}"),
                     "Could not open an agent pane. Retry using Run Now in Automations.".to_string())
                };
                self.push_inbox_notification(
                    InboxNotificationEntry {
                        id: format!("auto-run-{}", Uuid::new_v4()),
                        title,
                        body,
                        category: "Automation launch".to_string(),
                        is_error: spawned.is_none(),
                        is_automation: true,
                        pane_id: spawned,
                        space_id: Some(self.model.active_space_id),
                        timestamp_ms: now_unix_ms(),
                    },
                    cx,
                );
            }
        }
    }

    fn on_surface_event(
        &mut self,
        _view: &Entity<SurfaceView>,
        event: &SurfaceViewEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SurfaceViewEvent::Focused(pane_id) => {
                self.renaming_tab = None;
                self.overlay = OverlayKind::None;
                self.confirming_delete_space = None;
                self.model.focus_pane(*pane_id);
                self.activity.mark_focused(*pane_id);
                self.sync_active_pane_flags(cx);
                cx.notify();
            }
        }
    }

    fn collect_running_agent_panes(&self, cx: &gpui::App) -> HashSet<PaneId> {
        self.pane_surfaces
            .iter()
            .filter_map(|(&pid, surf)| match surf {
                PaneSurface::Agent(view) if view.read(cx).is_running() => Some(pid),
                _ => None,
            })
            .collect()
    }

    fn push_advanced_task_column_remote(
        &mut self,
        space_id: SpaceId,
        task: term_core::KanbanTask,
        target_col: TaskColumn,
        cx: &mut Context<Self>,
    ) {
        if task.external.is_none() {
            return;
        }
        // Prefer delegating to an existing KanbanView in this Space (uses its live sync queue & secrets)
        if let Some(PaneSurface::Kanban(view)) =
            self.primary_view_surfaces.get(&(space_id, PrimaryViewKind::Kanban))
        {
            let task_id = task.id;
            view.update(cx, |kb, cx| {
                kb.push_task_column_remote(task_id, target_col, cx);
            });
            return;
        }
        for (&pid, surf) in &self.pane_surfaces {
            if let PaneSurface::Kanban(view) = surf {
                let sid = self
                    .model
                    .find_pane_location(pid)
                    .map(|(s, _)| s)
                    .unwrap_or(self.model.active_space_id);
                if sid == space_id {
                    let task_id = task.id;
                    view.update(cx, |kb, cx| {
                        kb.push_task_column_remote(task_id, target_col, cx);
                    });
                    return;
                }
            }
        }

        // Fallback: no KanbanView currently mounted for this Space — push asynchronously via Keychain
        let Some(ext) = task.external.clone() else {
            return;
        };
        let Some(space) = self.model.spaces.iter().find(|s| s.id == space_id) else {
            return;
        };
        let mut cfg = space.kanban_sync.clone();
        let kc_key = keychain_account_key_for_space(space_id, ext.provider);
        let kc_legacy = keychain_account_key(&space.name, ext.provider);
        cx.spawn(async move |_, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    match ext.provider {
                        IssueSyncProvider::Linear => {
                            if cfg.linear.api_key.trim().is_empty()
                                && let Some(secret) = keychain_get_secret(&kc_key)
                                    .or_else(|| keychain_get_secret(&kc_legacy))
                            {
                                cfg.linear.api_key = secret;
                            }
                            let _ = push_linear_issue_column(
                                &cfg.linear,
                                &ext.external_id,
                                target_col,
                            );
                        }
                        IssueSyncProvider::Jira => {
                            if cfg.jira.api_token.trim().is_empty()
                                && let Some(secret) = keychain_get_secret(&kc_key)
                                    .or_else(|| keychain_get_secret(&kc_legacy))
                            {
                                cfg.jira.api_token = secret;
                            }
                            let _ = push_jira_issue_column(&cfg.jira, &ext.key, target_col);
                        }
                    }
                })
                .await;
        })
        .detach();
    }

    fn notify_kanban_warning_for_space(
        &self,
        space_id: SpaceId,
        message: String,
        cx: &mut Context<Self>,
    ) {
        for (&pid, surf) in &self.pane_surfaces {
            if let PaneSurface::Kanban(view) = surf {
                let sid = self
                    .model
                    .find_pane_location(pid)
                    .map(|(s, _)| s)
                    .unwrap_or(self.model.active_space_id);
                if sid == space_id {
                    let msg = message.clone();
                    view.update(cx, |kb, cx| kb.show_warning_banner(msg, cx));
                }
            }
        }
        if let Some(PaneSurface::Kanban(view)) =
            self.primary_view_surfaces.get(&(space_id, PrimaryViewKind::Kanban))
        {
            view.update(cx, |kb, cx| kb.show_warning_banner(message, cx));
        }
    }

    fn sync_kanban_configs_for_space(
        &self,
        space_id: SpaceId,
        exclude_entity: Option<EntityId>,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.model.spaces.iter().find(|s| s.id == space_id) else {
            return;
        };
        let cfg = space.kanban_sync.clone();

        for (&pid, surf) in &self.pane_surfaces {
            if let PaneSurface::Kanban(view) = surf {
                if exclude_entity == Some(view.entity_id()) {
                    continue;
                }
                let sid = self
                    .model
                    .find_pane_location(pid)
                    .map(|(s, _)| s)
                    .unwrap_or(self.model.active_space_id);
                if sid == space_id {
                    let c = cfg.clone();
                    view.update(cx, |kb, cx| kb.sync_config(c, cx));
                }
            }
        }
        if let Some(PaneSurface::Kanban(view)) =
            self.primary_view_surfaces.get(&(space_id, PrimaryViewKind::Kanban))
            && exclude_entity != Some(view.entity_id())
        {
            view.update(cx, |kb, cx| kb.sync_config(cfg, cx));
        }
    }

    fn push_inbox_notification(&mut self, entry: InboxNotificationEntry, cx: &mut Context<Self>) {
        const MAX_INBOX_NOTIFICATIONS: usize = 60;
        if self.inbox_notifications.len() >= MAX_INBOX_NOTIFICATIONS {
            self.inbox_notifications.pop_back();
        }
        self.inbox_notifications.push_front(entry);
        self.sync_all_inbox_views(cx);
    }

    fn collect_inbox_live_feed(&self, cx: &gpui::App) -> InboxLiveFeed {
        let spaces_tasks: Vec<InboxSpaceTasks> = self
            .model
            .spaces
            .iter()
            .map(|space| InboxSpaceTasks {
                space_id: space.id,
                space_name: space.name.clone(),
                tasks: space.tasks.clone(),
            })
            .collect();

        let mut agents = Vec::new();
        let mut seen_agent_panes = HashSet::new();

        for (&pane_id, surface) in &self.pane_surfaces {
            let PaneSurface::Agent(view) = surface else {
                continue;
            };
            seen_agent_panes.insert(pane_id);
            let agent = view.read(cx);
            let (space_id, tab_id) = self
                .model
                .find_pane_location(pane_id)
                .map(|(sid, tid)| (sid, Some(tid)))
                .unwrap_or((self.model.active_space_id, None));
            let space = self.model.space(space_id);
            let space_name = space
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "Workspace".to_string());
            let linked_task_title = self.model.spaces.iter().find_map(|s| {
                s.tasks
                    .iter()
                    .find(|t| t.linked_pane_id == Some(pane_id))
                    .map(|t| t.title.clone())
            });
            let tab_custom_name = space.and_then(|s| {
                tab_id.and_then(|tid| {
                    s.tabs
                        .iter()
                        .find(|t| t.id == tid)
                        .and_then(|t| t.custom_title.clone())
                })
            });
            let dir_name = agent
                .cwd
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| space_name.clone());
            let title = linked_task_title
                .or(tab_custom_name)
                .unwrap_or_else(|| format!("{} · {}", agent.backend.display_name(), dir_name));

            let pane_state = self.activity.pane_state(pane_id);
            let (needs_attention, attention_msg, attention_ts) = match &pane_state {
                ActivityState::NeedsAttention {
                    message,
                    timestamp_ms,
                } => (true, Some(message.clone()), *timestamp_ms),
                _ => (false, None, 0),
            };
            let is_error = matches!(pane_state, ActivityState::Exited(Some(code)) if code != 0);
            let is_running = agent.is_running();
            let status_label = if needs_attention {
                "Needs Approval".to_string()
            } else if is_error {
                "Error".to_string()
            } else if is_running {
                "Running".to_string()
            } else {
                "Ready".to_string()
            };

            let mut summary_parts = vec![
                format!("**Backend:** {}", agent.backend.display_name()),
                format!(
                    "**Mode:** {} · **Effort:** {}",
                    agent.mode.label(),
                    agent.effort.label()
                ),
                format!("**Directory:** `{}`", agent.cwd.display()),
            ];
            if let Some(msg) = attention_msg {
                summary_parts.insert(0, format!("> {msg}"));
            }

            let updated_ms = self
                .agent_pane_updated_ms
                .get(&pane_id)
                .copied()
                .unwrap_or(0)
                .max(attention_ts);

            agents.push(InboxAgentSnapshot {
                pane_id,
                space_id,
                space_name,
                title,
                backend_label: agent.backend.display_name().to_string(),
                status_label,
                summary: summary_parts.join("\n\n"),
                needs_attention,
                is_error,
                is_running,
                updated_ms,
                plan_steps: Vec::new(),
                subagent_count: 0,
                running_subagents: 0,
            });
        }

        // Also include persisted Agent panes in inactive tabs that haven't been mounted yet
        for (&pane_id, desc) in &self.model.panes {
            if seen_agent_panes.contains(&pane_id) {
                continue;
            }
            let PaneDescriptor::Agent {
                cwd,
                backend,
                mode,
                effort,
                ..
            } = desc
            else {
                continue;
            };
            let space_id = self
                .model
                .find_pane_location(pane_id)
                .map(|(sid, _)| sid)
                .unwrap_or(self.model.active_space_id);
            let space_name = self
                .model
                .space(space_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "Workspace".to_string());
            let dir_name = cwd
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| space_name.clone());
            agents.push(InboxAgentSnapshot {
                pane_id,
                space_id,
                space_name,
                title: format!("{} · {}", backend.display_name(), dir_name),
                backend_label: backend.display_name().to_string(),
                status_label: "Idle".to_string(),
                summary: format!(
                    "**Backend:** {}\n\n**Mode:** {} · **Effort:** {}\n\n**Directory:** `{}`",
                    backend.display_name(),
                    mode.label(),
                    effort.label(),
                    cwd.display()
                ),
                needs_attention: false,
                is_error: false,
                is_running: false,
                updated_ms: self.agent_pane_updated_ms.get(&pane_id).copied().unwrap_or(0),
                plan_steps: Vec::new(),
                subagent_count: 0,
                running_subagents: 0,
            });
        }

        let mut notifications: Vec<InboxNotificationEntry> =
            self.inbox_notifications.iter().cloned().collect();
        let seen_ids: HashSet<String> = notifications.iter().map(|n| n.id.clone()).collect();
        for ev in self.activity.notifications() {
            let id = format!("att-{}", ev.id);
            if seen_ids.contains(&id) {
                continue;
            }
            // Avoid duplicating notifications already captured in inbox_notifications around the same timestamp & pane
            let already_tracked = notifications.iter().any(|existing| {
                existing.pane_id == Some(ev.pane_id)
                    && existing.timestamp_ms == ev.timestamp_ms
                    && existing.body == ev.message
            });
            if already_tracked {
                continue;
            }
            notifications.push(InboxNotificationEntry {
                id,
                title: ev
                    .title
                    .clone()
                    .unwrap_or_else(|| "Workspace Attention".to_string()),
                body: ev.message.clone(),
                category: "Notification".to_string(),
                is_error: false,
                is_automation: false,
                pane_id: Some(ev.pane_id),
                space_id: ev.space_id,
                timestamp_ms: ev.timestamp_ms,
            });
        }

        InboxLiveFeed {
            spaces_tasks,
            agents,
            notifications,
        }
    }

    fn sync_all_inbox_views(&self, cx: &mut Context<Self>) {
        let mut inbox_views: Vec<Entity<InboxView>> = self
            .pane_surfaces
            .values()
            .filter_map(|surf| match surf {
                PaneSurface::Inbox(v) => Some(v.clone()),
                _ => None,
            })
            .collect();
        for ((_, kind), surf) in &self.primary_view_surfaces {
            if let (PrimaryViewKind::Inbox, PaneSurface::Inbox(v)) = (kind, surf) {
                inbox_views.push(v.clone());
            }
        }
        if inbox_views.is_empty() {
            self.refresh_app_bridge_snapshot(cx);
            return;
        }
        let feed = self.collect_inbox_live_feed(cx);
        for view in inbox_views {
            let feed_clone = feed.clone();
            view.update(cx, |inbox, cx| inbox.sync_live_feed(feed_clone, cx));
        }
        self.refresh_app_bridge_snapshot(cx);
    }

    fn sync_all_kanban_views(&self, exclude_entity: Option<EntityId>, cx: &mut Context<Self>) {
        let kanban_panes: Vec<(PaneId, Entity<KanbanView>)> = self
            .pane_surfaces
            .iter()
            .filter_map(|(&pid, surf)| match surf {
                PaneSurface::Kanban(v) => Some((pid, v.clone())),
                _ => None,
            })
            .collect();

        for (pid, view) in kanban_panes {
            if exclude_entity == Some(view.entity_id()) {
                continue;
            }
            let sid = self
                .model
                .find_pane_location(pid)
                .map(|(s, _)| s)
                .unwrap_or(self.model.active_space_id);
            if let Some(space) = self.model.spaces.iter().find(|s| s.id == sid) {
                let tasks = space.tasks.clone();
                view.update(cx, |kb, cx| kb.sync_tasks(tasks, cx));
            }
        }

        // Also keep full-canvas Primary View Kanban surfaces synced per space
        for ((sid, kind), surf) in &self.primary_view_surfaces {
            let Some(space) = self.model.spaces.iter().find(|s| s.id == *sid) else {
                continue;
            };
            if let (PrimaryViewKind::Kanban, PaneSurface::Kanban(view)) = (kind, surf) {
                if exclude_entity == Some(view.entity_id()) {
                    continue;
                }
                let tasks = space.tasks.clone();
                view.update(cx, |kb, cx| kb.sync_tasks(tasks, cx));
            }
        }

        self.sync_all_inbox_views(cx);
    }

    /// Publishes fast in-memory workspace state (spaces, open panes, tasks, inbox items, active view)
    /// into `TermEmuAppBridge` without touching disk.
    pub fn refresh_app_bridge_snapshot(&self, cx: &gpui::App) {
        let Some(bridge) = self.app_bridge.as_ref() else {
            return;
        };

        let active_space = self.model.active_space();
        let active_space_id = self.model.active_space_id.0.to_string();
        let active_space_name = active_space
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Workspace".to_string());
        let cwd = self.model.focused_pane_cwd().to_string_lossy().to_string();
        let git_branch = active_space
            .and_then(|s| s.git.as_ref())
            .and_then(|g| g.branch.clone());
        let active_primary_view = self.active_primary_view.as_ref().map(|kind| match kind {
            PrimaryViewKind::Inbox => "inbox".to_string(),
            PrimaryViewKind::Notes => "notes".to_string(),
            PrimaryViewKind::Automations => "automations".to_string(),
            PrimaryViewKind::Kanban => "kanban".to_string(),
            PrimaryViewKind::DesignStudio => "design".to_string(),
            PrimaryViewKind::Whiteboard => "whiteboard".to_string(),
            PrimaryViewKind::ApiClient => "api".to_string(),
            PrimaryViewKind::DbClient => "db".to_string(),
            PrimaryViewKind::Agent => "agent".to_string(),
            PrimaryViewKind::Browser => "browser".to_string(),
            PrimaryViewKind::CodeEditor => "editor".to_string(),
            PrimaryViewKind::Files => "files".to_string(),
            PrimaryViewKind::SourceControl => "scm".to_string(),
            PrimaryViewKind::ProjectSearch => "search".to_string(),
            PrimaryViewKind::Diff => "diff".to_string(),
            PrimaryViewKind::External(id) => id.clone(),
        });

        let spaces: Vec<BridgeSpaceSummary> = self
            .model
            .spaces
            .iter()
            .map(|s| BridgeSpaceSummary {
                id: s.id.0.to_string(),
                name: s.name.clone(),
                cwd: s.root_dir.to_string_lossy().to_string(),
                tab_count: s.tabs.len(),
                task_count: s.tasks.len(),
            })
            .collect();

        let open_panes: Vec<BridgePaneSummary> = self
            .model
            .active_tab()
            .map(|tab| {
                tab.pane_ids()
                    .into_iter()
                    .filter_map(|pid| {
                        let desc = self.model.panes.get(&pid)?;
                        let kind = match desc {
                            PaneDescriptor::Terminal { .. } => "terminal",
                            PaneDescriptor::Agent { .. } => "agent",
                            PaneDescriptor::DiffView { .. } => "diff",
                            PaneDescriptor::FileExplorer { .. } => "files",
                            PaneDescriptor::Worktrees { .. } => "scm",
                            PaneDescriptor::Kanban { .. } => "kanban",
                            PaneDescriptor::DesignStudio { .. } => "design",
                            PaneDescriptor::Whiteboard { .. } => "whiteboard",
                            PaneDescriptor::ApiClient { .. } => "api",
                            PaneDescriptor::DbClient { .. } => "db",
                            PaneDescriptor::MarkdownEditor { .. } => "notes",
                            PaneDescriptor::Browser { .. } => "browser",
                            PaneDescriptor::SourceControl { .. } => "scm",
                            PaneDescriptor::CodeEditor { .. } => "editor",
                            PaneDescriptor::ProjectSearch { .. } => "search",
                            PaneDescriptor::Inbox { .. } => "inbox",
                            PaneDescriptor::Automations { .. } => "automations",
                            PaneDescriptor::SurfaceExtension { extension_id, .. } => {
                                extension_id.as_str()
                            }
                        }
                        .to_string();
                        let title = match self.pane_surfaces.get(&pid) {
                            Some(PaneSurface::Terminal(v)) => v.read(cx).session.read(cx).display_title().to_string(),
                            Some(PaneSurface::Agent(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::Browser(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::CodeEditor(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::Kanban(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::DesignStudio(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::MarkdownEditor(v)) => v.read(cx).display_title().to_string(),
                            Some(PaneSurface::Inbox(v)) => v.read(cx).display_title().to_string(),
                            _ => kind.clone(),
                        };
                        let pane_cwd = desc.cwd().to_string_lossy().to_string();
                        Some(BridgePaneSummary {
                            pane_id: pid.0.to_string(),
                            kind,
                            title,
                            cwd: pane_cwd,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let tasks = active_space.map(|s| s.tasks.clone()).unwrap_or_default();

        let feed = self.collect_inbox_live_feed(cx);
        let mut inbox_items: Vec<InboxItem> = Vec::new();
        inbox_items.extend(inbox_items_from_agents(&feed.agents));
        inbox_items.extend(inbox_items_from_notifications(&feed.notifications));
        for space_tasks in &feed.spaces_tasks {
            inbox_items.extend(inbox_items_from_kanban(&space_tasks.tasks));
            inbox_items.extend(local_task_inbox_items(&space_tasks.tasks));
            inbox_items.extend(inbox_items_from_task_subtasks(
                &space_tasks.tasks,
                space_tasks.space_id,
            ));
        }

        let browser_bridge_url = self.active_browser_bridge_url();

        bridge.update_live_state(
            active_space_id,
            active_space_name,
            cwd,
            git_branch,
            active_primary_view,
            spaces,
            open_panes,
            tasks,
            inbox_items,
            browser_bridge_url,
        );
    }

    /// Scans workspace notes, designs, whiteboards, and bookmarks on a background thread
    /// and updates the disk-backed portion of `TermEmuAppBridge`.
    fn refresh_app_bridge_disk_assets(&mut self, cx: &mut Context<Self>) {
        let Some(bridge) = self.app_bridge.clone() else {
            return;
        };
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        self.app_bridge_last_disk_root = Some(root_dir.clone());

        self._app_bridge_disk_task = Some(cx.spawn(async move |_this, cx| {
            let (notes, designs, whiteboards, bookmarks) = cx
                .background_executor()
                .spawn(async move {
                    let notes: Vec<String> = list_notes(&root_dir)
                        .into_iter()
                        .map(|n| {
                            n.path
                                .file_name()
                                .and_then(|f| f.to_str())
                                .map(ToString::to_string)
                                .unwrap_or(n.title)
                        })
                        .collect();
                    let designs: Vec<BridgeDesignSummary> = list_designs(&root_dir)
                        .into_iter()
                        .map(|doc| {
                            let vp = doc.viewport;
                            let artboards = doc
                                .artboards
                                .into_iter()
                                .map(|ab| (ab.id, ab.title, vp))
                                .collect();
                            BridgeDesignSummary {
                                id: doc.id,
                                title: doc.title,
                                artboards,
                            }
                        })
                        .collect();
                    let whiteboards: Vec<String> = list_whiteboards(&root_dir)
                        .into_iter()
                        .map(|wb| wb.name)
                        .collect();
                    let bookmarks = default_bookmarks_path()
                        .map(|p| load_browser_bookmarks(&p))
                        .unwrap_or_default();
                    (notes, designs, whiteboards, bookmarks)
                })
                .await;
            bridge.update_disk_assets(notes, designs, whiteboards, bookmarks);
        }));
    }

    fn open_primary_view_non_toggling(
        &mut self,
        kind: PrimaryViewKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_tab = None;
        self.overlay = OverlayKind::None;
        self.confirming_delete_space = None;
        if self.pane_launcher_popup.get().is_some() {
            bezel::ui::popover::close_popup(self, cx, |v| &mut v.pane_launcher_popup);
        }
        let space_id = self.model.active_space_id;
        self.ensure_primary_view_spawned(space_id, &kind, window, cx);
        if !self.primary_view_surfaces.contains_key(&(space_id, kind.clone())) {
            return;
        }
        if kind == PrimaryViewKind::Inbox {
            self.sync_all_inbox_views(cx);
        }
        self.focus_primary_view(space_id, &kind, window, cx);
        self.active_primary_view = Some(kind);
        cx.notify();
    }

    fn open_inspector_non_toggling(
        &mut self,
        kind: InspectorKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.renaming_tab = None;
        self.overlay = OverlayKind::None;

        if kind == InspectorKind::Diff && self.preview_selected_worktree(window, cx) {
            return;
        }
        let already_open = self.model.active_tab().and_then(|tab| {
            tab.pane_ids().into_iter().find(|pid| {
                self.model
                    .panes
                    .get(pid)
                    .and_then(InspectorKind::from_descriptor)
                    == Some(kind)
            })
        });
        if let Some(pid) = already_open {
            self.model.focus_pane(pid);
            self.focus_active_terminal(window, cx);
            cx.notify();
            return;
        }
        self.toggle_or_swap_inspector(kind, window, cx);
    }

    fn trigger_app_bridge_kanban_sync(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.model.active_space() else {
            return;
        };
        let space_id = space.id;
        let space_name = space.name.clone();
        let mut cfg = space.kanban_sync.clone();

        self._app_bridge_kanban_sync_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let lin_key = keychain_account_key_for_space(space_id, IssueSyncProvider::Linear);
                    let lin_legacy = keychain_account_key(&space_name, IssueSyncProvider::Linear);
                    if cfg.linear.api_key.trim().is_empty()
                        && let Some(secret) =
                            keychain_get_secret(&lin_key).or_else(|| keychain_get_secret(&lin_legacy))
                    {
                        cfg.linear.api_key = secret;
                    }

                    let jira_key = keychain_account_key_for_space(space_id, IssueSyncProvider::Jira);
                    let jira_legacy = keychain_account_key(&space_name, IssueSyncProvider::Jira);
                    if cfg.jira.api_token.trim().is_empty()
                        && let Some(secret) =
                            keychain_get_secret(&jira_key).or_else(|| keychain_get_secret(&jira_legacy))
                    {
                        cfg.jira.api_token = secret;
                    }

                    let mut incoming = Vec::new();
                    let mut summaries = Vec::new();
                    let mut linear_viewer = None;
                    let mut known_members = Vec::new();

                    if cfg.linear.is_configured() {
                        match fetch_linear_sync_bundle(&cfg.linear) {
                            Ok(bundle) => {
                                summaries.push(format!("Linear: {}", bundle.tasks.len()));
                                incoming.extend(bundle.tasks);
                                if bundle.viewer.is_some() {
                                    linear_viewer = bundle.viewer;
                                }
                                if !bundle.members.is_empty() {
                                    known_members = bundle.members;
                                }
                            }
                            Err(err) => {
                                summaries.push(format!("Linear error: {err}"));
                            }
                        }
                    }

                    if cfg.jira.is_configured() {
                        match fetch_jira_issues(&cfg.jira) {
                            Ok(tasks) => {
                                summaries.push(format!("Jira: {}", tasks.len()));
                                incoming.extend(tasks);
                            }
                            Err(err) => {
                                summaries.push(format!("Jira error: {err}"));
                            }
                        }
                    }

                    (incoming, summaries, linear_viewer, known_members)
                })
                .await;

            let (incoming, summaries, linear_viewer, known_members) = outcome;
            let _ = this.update(cx, |workspace, cx| {
                if let Some(space) = workspace.model.space_mut(space_id) {
                    if !incoming.is_empty() {
                        let (merged, _stats) = merge_synced_tasks(&space.tasks, incoming);
                        space.tasks = merged;
                    }
                    if let Some(viewer) = linear_viewer {
                        space.kanban_sync.linear_viewer = Some(viewer);
                    }
                    if !known_members.is_empty() {
                        space.kanban_sync.known_members = known_members;
                    }
                    space.kanban_sync.last_sync_ms = Some(now_unix_ms());
                    if !summaries.is_empty() {
                        space.kanban_sync.last_sync_summary = Some(summaries.join(" · "));
                    }
                }
                workspace.sync_kanban_configs_for_space(space_id, None, cx);
                workspace.sync_all_kanban_views(None, cx);
                workspace.schedule_persist(cx);
                workspace.refresh_app_bridge_snapshot(cx);
                cx.notify();
            });
        }));
    }

    fn execute_app_bridge_command(
        &mut self,
        cmd: AppBridgeCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            AppBridgeCommand::Navigate { target } => match target.as_str() {
                "terminal" => {
                    self.overlay = OverlayKind::None;
                    self.exit_primary_view(window, cx);
                    if let Some(pid) = self.model.active_tab().and_then(|tab| {
                        tab.pane_ids()
                            .into_iter()
                            .find(|pid| self.pane_sessions.contains_key(pid))
                    }) {
                        self.model.focus_pane(pid);
                    }
                    self.focus_active_terminal(window, cx);
                }
                "agent" => {
                    self.overlay = OverlayKind::None;
                    self.exit_primary_view(window, cx);
                    if let Some(pid) = self.find_extension_pane_in_active_tab("builtin.agent") {
                        self.model.focus_pane(pid);
                        self.focus_active_terminal(window, cx);
                    } else {
                        self.spawn_default_agent_pane(window, cx);
                    }
                }
                "kanban" => self.open_primary_view_non_toggling(PrimaryViewKind::Kanban, window, cx),
                "inbox" => self.open_primary_view_non_toggling(PrimaryViewKind::Inbox, window, cx),
                "design" | "designs" | "design_studio" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::DesignStudio, window, cx);
                }
                "notes" | "markdown" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::Notes, window, cx);
                }
                "whiteboard" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::Whiteboard, window, cx);
                }
                "api" | "api_client" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::ApiClient, window, cx);
                }
                "db" | "db_client" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::DbClient, window, cx);
                }
                "automations" => {
                    self.open_primary_view_non_toggling(PrimaryViewKind::Automations, window, cx);
                }
                "browser" => {
                    self.overlay = OverlayKind::None;
                    self.active_primary_view = None;
                    self.open_browser_pane(None, window, cx);
                }
                "editor" | "code_editor" => {
                    self.overlay = OverlayKind::None;
                    self.active_primary_view = None;
                    if let Some(pid) = self.find_extension_pane_in_active_tab("builtin.editor") {
                        self.model.focus_pane(pid);
                        self.focus_active_terminal(window, cx);
                    } else {
                        self.open_code_editor_pane_for_active(window, cx);
                    }
                }
                "diff" => self.open_inspector_non_toggling(InspectorKind::Diff, window, cx),
                "search" => self.open_inspector_non_toggling(InspectorKind::Search, window, cx),
                "scm" | "git" => self.open_inspector_non_toggling(InspectorKind::Scm, window, cx),
                "worktrees" => {
                    self.focus_git_worktrees(window, cx);
                }
                "files" => self.open_inspector_non_toggling(InspectorKind::Files, window, cx),
                "settings" if !matches!(self.overlay, OverlayKind::Settings) => {
                    self.toggle_settings(window, cx);
                }
                _ => {}
            },

            AppBridgeCommand::KanbanCreate {
                title,
                description,
                column,
                priority,
                assignee,
                labels,
            } => {
                if let Some(space) = self.model.active_space_mut() {
                    let mut task = KanbanTask::new(title, description);
                    task.column = column;
                    task.priority = priority;
                    task.assignee = assignee;
                    task.labels = labels;
                    space.tasks.push(task);
                }
                self.sync_all_kanban_views(None, cx);
                self.schedule_persist(cx);
                cx.notify();
            }

            AppBridgeCommand::KanbanUpdate {
                task_id,
                column,
                priority,
                title,
                description,
                assignee,
            } => {
                let space_id = self.model.active_space_id;
                let mut remote_column_push: Option<(KanbanTask, TaskColumn)> = None;
                if let Some(space) = self.model.active_space_mut()
                    && let Some(idx) = find_task_index_by_query(&space.tasks, &task_id)
                    && let Some(task) = space.tasks.get_mut(idx)
                {
                    if let Some(col) = column {
                        if task.column != col && task.external.is_some() {
                            remote_column_push = Some((task.clone(), col));
                        }
                        task.column = col;
                    }
                    if let Some(prio) = priority {
                        task.priority = prio;
                    }
                    if let Some(t) = title {
                        task.title = t;
                    }
                    if let Some(d) = description {
                        task.description = d;
                    }
                    if let Some(a) = assignee {
                        task.assignee = if a.is_empty() { None } else { Some(a) };
                    }
                    task.touch();
                }
                if let Some((task_snapshot, col)) = remote_column_push {
                    self.push_advanced_task_column_remote(space_id, task_snapshot, col, cx);
                }
                self.sync_all_kanban_views(None, cx);
                self.schedule_persist(cx);
                cx.notify();
            }

            AppBridgeCommand::KanbanSync => {
                self.trigger_app_bridge_kanban_sync(cx);
            }

            AppBridgeCommand::Notify {
                title,
                body,
                is_error,
            } => {
                let ts = now_unix_ms();
                let pane_id = self.model.focused_pane_id();
                let space_id = Some(self.model.active_space_id);
                let tab_id = self.model.active_tab().map(|t| t.id);
                self.push_inbox_notification(
                    InboxNotificationEntry {
                        id: format!("bridge-notif-{}-{ts}", Uuid::new_v4()),
                        title: title.clone(),
                        body: body.clone(),
                        category: "Agent".to_string(),
                        is_error,
                        is_automation: false,
                        pane_id,
                        space_id,
                        timestamp_ms: ts,
                    },
                    cx,
                );
                if let Some(pid) = pane_id {
                    self.activity.mark_attention(
                        pid,
                        space_id,
                        tab_id,
                        Some(title),
                        body,
                        ts,
                        false,
                    );
                }
                cx.notify();
            }

            AppBridgeCommand::EditorOpen { path, line } => {
                let resolved = if path.is_absolute() {
                    path
                } else {
                    let base = self
                        .model
                        .active_space()
                        .map(|s| s.root_dir.clone())
                        .unwrap_or_else(|| self.model.focused_pane_cwd());
                    base.join(path)
                };
                self.open_file_in_code_editor(resolved, line, window, cx);
            }

            AppBridgeCommand::DiffOpen => {
                self.open_inspector_non_toggling(InspectorKind::Diff, window, cx);
            }

            AppBridgeCommand::BrowserNavigate { url, pane_id } => {
                self.open_browser_pane_for_pane(pane_id, Some(url), false, window, cx);
            }

            AppBridgeCommand::BrowserBookmarkAdd {
                title,
                url,
                folder,
                pinned_to_bar,
            } => {
                if let Some(path) = default_bookmarks_path() {
                    let mut bookmarks = load_browser_bookmarks(&path);
                    let normalized = normalize_bookmark_url(&url);
                    if !normalized.is_empty() {
                        if let Some(existing) = bookmarks
                            .iter_mut()
                            .find(|b| normalize_bookmark_url(&b.url) == normalized)
                        {
                            existing.title = title;
                            existing.url = normalized;
                            existing.folder = folder;
                            existing.pinned_to_bar = pinned_to_bar;
                        } else {
                            bookmarks.push(BrowserBookmark {
                                id: Uuid::new_v4(),
                                title,
                                url: normalized,
                                folder,
                                pinned_to_bar,
                                created_ms: now_unix_ms(),
                            });
                        }
                        if let Err(err) = save_browser_bookmarks(&path, &bookmarks) {
                            tracing::warn!("AppBridge failed to save browser bookmark: {err}");
                        }
                    }
                }
                self.refresh_app_bridge_disk_assets(cx);
            }

            AppBridgeCommand::TerminalRun { command, new_tab } => {
                if new_tab {
                    self.spawn_new_tab_in_space(self.model.active_space_id, None, window, cx);
                }
                let target_pane = self
                    .model
                    .focused_pane_id()
                    .filter(|pid| self.pane_sessions.contains_key(pid))
                    .or_else(|| {
                        self.model.active_tab().and_then(|tab| {
                            tab.pane_ids()
                                .into_iter()
                                .find(|pid| self.pane_sessions.contains_key(pid))
                        })
                    });
                let target_pane = match target_pane {
                    Some(pid) => Some(pid),
                    None => {
                        self.spawn_new_tab_in_space(self.model.active_space_id, None, window, cx);
                        self.model
                            .focused_pane_id()
                            .filter(|pid| self.pane_sessions.contains_key(pid))
                    }
                };
                if let Some(pid) = target_pane
                    && let Some(session) = self.pane_sessions.get(&pid)
                {
                    let mut payload = command;
                    if !payload.ends_with('\n') && !payload.ends_with('\r') {
                        payload.push('\r');
                    }
                    session.read(cx).engine.write_bytes(payload.as_bytes());
                }
            }

            AppBridgeCommand::Design {
                request_id,
                space_id,
                implicit_space,
                pane_id,
                action,
                args,
            } => self.handle_design_request(
                design_bridge::Request { request_id, space_id, implicit_space, pane_id, action, args }, window, cx,
            ),

            AppBridgeCommand::WhiteboardMermaid {
                board_name,
                mermaid,
            } => {
                let space_id = self.model.active_space_id;
                let root_dir = self
                    .model
                    .active_space()
                    .map(|s| s.root_dir.clone())
                    .unwrap_or_else(|| self.model.focused_pane_cwd());
                let source = extract_mermaid_block(&mermaid).unwrap_or(mermaid);
                let compiled = compile_mermaid_to_whiteboard(&source, Vec2::new(120.0, 120.0));

                let target_board_path = if let Some(ref desired) = board_name {
                    let existing = list_whiteboards(&root_dir)
                        .into_iter()
                        .find(|wb| wb.name.eq_ignore_ascii_case(desired))
                        .map(|wb| wb.path);
                    match existing {
                        Some(p) => Some(p),
                        None => create_whiteboard_file(&root_dir, desired, WhiteboardTemplate::Blank)
                            .ok()
                            .map(|(p, _)| p),
                    }
                } else {
                    create_whiteboard_file(&root_dir, "Agent Diagram", WhiteboardTemplate::Blank)
                        .ok()
                        .map(|(p, _)| p)
                };

                if let Some(path) = target_board_path {
                    let mut doc = load_whiteboard(&path).unwrap_or_default();
                    if !compiled.is_empty() {
                        doc.elements = compiled;
                    }
                    if let Err(err) = save_whiteboard(&path, &doc) {
                        tracing::warn!("AppBridge failed to save whiteboard: {err}");
                    }
                    let agent_config = cx.global::<AppThemeState>().settings.agent_config.clone();
                    let view = cx.new(|cx| {
                        WhiteboardView::new(root_dir, Some(path), agent_config, window, cx)
                    });
                    let sub = cx.subscribe_in(&view, window, Self::on_whiteboard_event);
                    self.primary_view_surfaces.insert(
                        (space_id, PrimaryViewKind::Whiteboard),
                        PaneSurface::Whiteboard(view),
                    );
                    self.primary_view_subscriptions
                        .insert((space_id, PrimaryViewKind::Whiteboard), vec![sub]);
                }

                self.open_primary_view_non_toggling(PrimaryViewKind::Whiteboard, window, cx);
                self.refresh_app_bridge_disk_assets(cx);
            }

            AppBridgeCommand::NoteWrite {
                title,
                content,
                open,
            } => {
                let space_id = self.model.active_space_id;
                let root_dir = self
                    .model
                    .active_space()
                    .map(|s| s.root_dir.clone())
                    .unwrap_or_else(|| self.model.focused_pane_cwd());
                let slug = term_core::markdown_doc::slugify_note(&title);
                let note_path = notes_root(&root_dir).join(format!("{slug}.md"));
                if let Err(err) = term_core::markdown_doc::save_note_raw(&note_path, &title, &content)
                {
                    tracing::warn!("AppBridge failed to write note '{}': {err}", title);
                }

                if open {
                    self.primary_view_surfaces
                        .remove(&(space_id, PrimaryViewKind::Notes));
                    self.primary_view_subscriptions
                        .remove(&(space_id, PrimaryViewKind::Notes));
                    self.open_primary_view_non_toggling(PrimaryViewKind::Notes, window, cx);
                }
                self.refresh_app_bridge_disk_assets(cx);
            }
        }
    }

    fn on_terminal_session_event(
        &mut self,
        _session: &Entity<TerminalSession>,
        event: &TerminalSessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalSessionEvent::TitleChanged => {
                cx.notify();
            }
            TerminalSessionEvent::CwdChanged { pane_id, cwd } => {
                self.model.update_pane_cwd(*pane_id, cwd.clone());
                self.refresh_titlebar_diff_stats(cx);
                self.schedule_persist(cx);
                cx.notify();
            }
            TerminalSessionEvent::OutputActivity { pane_id } => {
                if self.activity.mark_output(*pane_id, now_unix_ms()) {
                    cx.notify();
                }
            }
            TerminalSessionEvent::Bell { pane_id } => {
                let bell_behavior = cx.global::<AppThemeState>().settings.bell_behavior;
                if bell_behavior == BellBehavior::Silent {
                    return;
                }
                if bell_behavior == BellBehavior::VisualFlash
                    && let Some(PaneSurface::Terminal(view)) = self.pane_surfaces.get(pane_id).cloned()
                {
                    view.update(cx, |terminal_view, cx| {
                        terminal_view.trigger_bell_flash(cx);
                    });
                }
                if bell_behavior == BellBehavior::AudibleAndBadge {
                    trigger_system_beep();
                }

                let location = self.model.find_pane_location(*pane_id);
                let is_focused = self.model.focused_pane_id() == Some(*pane_id);
                let title = self
                    .pane_sessions
                    .get(pane_id)
                    .map(|session| session.read(cx).display_title().to_string());
                let ts = now_unix_ms();
                let bell_msg = "Bell ring — terminal requests attention".to_string();
                self.activity.mark_attention(
                    *pane_id,
                    location.map(|loc| loc.0),
                    location.map(|loc| loc.1),
                    title.clone(),
                    bell_msg.clone(),
                    ts,
                    is_focused,
                );
                self.push_inbox_notification(
                    InboxNotificationEntry {
                        id: format!("bell-{}-{ts}", pane_id.0),
                        title: title.unwrap_or_else(|| "Terminal Bell".to_string()),
                        body: bell_msg,
                        category: "Terminal".to_string(),
                        is_error: false,
                        is_automation: false,
                        pane_id: Some(*pane_id),
                        space_id: location.map(|loc| loc.0),
                        timestamp_ms: ts,
                    },
                    cx,
                );
                cx.notify();
            }
            TerminalSessionEvent::Notification {
                pane_id,
                title,
                body,
            } => {
                let location = self.model.find_pane_location(*pane_id);
                let is_focused = self.model.focused_pane_id() == Some(*pane_id);
                let resolved_title = title.clone().or_else(|| {
                    self.pane_sessions
                        .get(pane_id)
                        .map(|session| session.read(cx).display_title().to_string())
                });
                let ts = now_unix_ms();
                self.activity.mark_attention(
                    *pane_id,
                    location.map(|loc| loc.0),
                    location.map(|loc| loc.1),
                    resolved_title.clone(),
                    body.clone(),
                    ts,
                    is_focused,
                );
                self.push_inbox_notification(
                    InboxNotificationEntry {
                        id: format!("osc-{}-{ts}", pane_id.0),
                        title: resolved_title.unwrap_or_else(|| "Terminal Notification".to_string()),
                        body: body.clone(),
                        category: "Notification".to_string(),
                        is_error: false,
                        is_automation: false,
                        pane_id: Some(*pane_id),
                        space_id: location.map(|loc| loc.0),
                        timestamp_ms: ts,
                    },
                    cx,
                );
                cx.notify();
            }
            TerminalSessionEvent::Exited { pane_id, exit_code } => {
                self.activity.mark_exited(*pane_id, *exit_code);
                if let Some(code) = exit_code
                    && *code != 0
                {
                    let location = self.model.find_pane_location(*pane_id);
                    let term_title = self
                        .pane_sessions
                        .get(pane_id)
                        .map(|session| session.read(cx).display_title().to_string())
                        .unwrap_or_else(|| "Terminal".to_string());
                    let ts = now_unix_ms();
                    self.push_inbox_notification(
                        InboxNotificationEntry {
                            id: format!("exit-{}-{ts}", pane_id.0),
                            title: format!("{term_title} exited ({code})"),
                            body: format!("Shell process exited with non-zero status code `{code}`."),
                            category: "Terminal".to_string(),
                            is_error: true,
                            is_automation: false,
                            pane_id: Some(*pane_id),
                            space_id: location.map(|loc| loc.0),
                            timestamp_ms: ts,
                        },
                        cx,
                    );
                }
                let close_policy = cx.global::<AppThemeState>().settings.close_on_exit;
                let should_close = match close_policy {
                    CloseOnExit::KeepOpen => false,
                    CloseOnExit::CloseIfClean => matches!(exit_code, Some(0) | Some(130)),
                    CloseOnExit::AlwaysClose => true,
                };
                if should_close {
                    self.close_specific_pane(*pane_id, window, cx);
                } else {
                    cx.notify();
                }
            }
        }
    }

    pub fn collect_live_titles(&self, cx: &gpui::App) -> HashMap<PaneId, String> {
        let mut titles = HashMap::new();
        for (&pane_id, surface) in &self.pane_surfaces {
            match surface {
                PaneSurface::Terminal(_) => {
                    if let Some(session) = self.pane_sessions.get(&pane_id) {
                        titles.insert(pane_id, session.read(cx).display_title().to_string());
                    }
                }
                PaneSurface::Agent(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Diff(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::FileExplorer(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Kanban(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::DesignStudio(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Whiteboard(view) => {
                    let count = view.read(cx).element_count();
                    let title = if count > 0 {
                        format!("Whiteboard ({count})")
                    } else {
                        "Whiteboard".to_string()
                    };
                    titles.insert(pane_id, title);
                }
                PaneSurface::ApiClient(view) => {
                    titles.insert(pane_id, view.read(cx).summary_title());
                }
                PaneSurface::DbClient(view) => {
                    titles.insert(pane_id, view.read(cx).summary_title());
                }
                PaneSurface::MarkdownEditor(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Browser(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::SourceControl(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::CodeEditor(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::ProjectSearch(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Inbox(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::Automations(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
                PaneSurface::SurfaceExtension(view) => {
                    titles.insert(pane_id, view.read(cx).display_title().to_string());
                }
            }
        }
        titles
    }

    pub fn pane_display_title(&self, pane_id: PaneId, cx: &gpui::App) -> SharedString {
        if let Some(surface) = self.pane_surfaces.get(&pane_id) {
            match surface {
                PaneSurface::Terminal(_) => {
                    if let Some(session) = self.pane_sessions.get(&pane_id) {
                        return session.read(cx).display_title();
                    }
                }
                PaneSurface::Agent(view) => return view.read(cx).display_title(),
                PaneSurface::Diff(view) => return view.read(cx).display_title(),
                PaneSurface::FileExplorer(view) => return view.read(cx).display_title(),
                PaneSurface::Kanban(view) => return view.read(cx).display_title(),
                PaneSurface::DesignStudio(view) => return view.read(cx).display_title(),
                PaneSurface::Whiteboard(view) => {
                    let count = view.read(cx).element_count();
                    if count > 0 {
                        return SharedString::from(format!("whiteboard ({count})"));
                    }
                    return SharedString::from("whiteboard");
                }
                PaneSurface::ApiClient(view) => {
                    return SharedString::from(view.read(cx).summary_title());
                }
                PaneSurface::DbClient(view) => {
                    return SharedString::from(view.read(cx).summary_title());
                }
                PaneSurface::MarkdownEditor(view) => return view.read(cx).display_title(),
                PaneSurface::Browser(view) => return view.read(cx).display_title(),
                PaneSurface::SourceControl(view) => return view.read(cx).display_title(),
                PaneSurface::CodeEditor(view) => return view.read(cx).display_title(),
                PaneSurface::ProjectSearch(view) => return view.read(cx).display_title(),
                PaneSurface::Inbox(view) => return view.read(cx).display_title(),
                PaneSurface::Automations(view) => return view.read(cx).display_title(),
                PaneSurface::SurfaceExtension(view) => return view.read(cx).display_title(),
            }
        }
        if let Some(desc) = self.model.panes.get(&pane_id) {
            match desc {
                PaneDescriptor::Agent { .. } => {
                    return SharedString::from(fun_agent_session_name(
                        pane_id.0.as_u64_pair().0,
                    ));
                }
                PaneDescriptor::DiffView { repo_root } => {
                    let repo = repo_root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("repo");
                    return SharedString::from(format!("diff · {repo}"));
                }
                PaneDescriptor::FileExplorer { root_dir } => {
                    let name = root_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("files");
                    return SharedString::from(format!("files · {name}"));
                }
                PaneDescriptor::Worktrees { .. } => return SharedString::from("Git"),
                PaneDescriptor::Kanban { .. } => {
                    return SharedString::from("tasks");
                }
                PaneDescriptor::DesignStudio { .. } => {
                    return SharedString::from("design studio");
                }
                PaneDescriptor::Whiteboard { .. } => {
                    return SharedString::from("whiteboard");
                }
                PaneDescriptor::ApiClient { .. } => {
                    return SharedString::from("API Client");
                }
                PaneDescriptor::DbClient { .. } => {
                    return SharedString::from("DB Client");
                }
                PaneDescriptor::MarkdownEditor { .. } => {
                    return SharedString::from("notes");
                }
                PaneDescriptor::Browser { .. } => {
                    return SharedString::from("meridian browser");
                }
                PaneDescriptor::SourceControl { .. } => {
                    return SharedString::from("Git");
                }
                PaneDescriptor::CodeEditor { .. } => {
                    return SharedString::from("code editor");
                }
                PaneDescriptor::ProjectSearch { .. } => {
                    return SharedString::from("search");
                }
                PaneDescriptor::Inbox { .. } => {
                    return SharedString::from("inbox");
                }
                PaneDescriptor::Automations { .. } => {
                    return SharedString::from("automations");
                }
                PaneDescriptor::SurfaceExtension { extension_id, .. } => {
                    let title = self
                        .extension_registry
                        .get(extension_id)
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| extension_id.clone());
                    return SharedString::from(title);
                }
                PaneDescriptor::Terminal { cwd, .. } => {
                    if let Some(name) = cwd.file_name().and_then(|n| n.to_str()) {
                        return SharedString::from(name.to_string());
                    }
                }
            }
        }
        SharedString::from("shell")
    }

    pub fn tab_display_title(&self, tab: &Tab, cx: &gpui::App) -> SharedString {
        if let Some(custom) = &tab.custom_title {
            return SharedString::from(custom.clone());
        }
        self.pane_display_title(tab.focused_pane_id, cx)
    }

    /// Display label for a sidebar thread or multi-pane app collection: honors custom names,
    /// summarizes multi-pane groupings cleanly, and falls back to the focused pane's live title.
    pub fn tab_collection_display_title(&self, tab: &Tab, cx: &gpui::App) -> SharedString {
        if let Some(custom) = &tab.custom_title {
            return SharedString::from(custom.clone());
        }
        let pane_ids = tab.pane_ids();
        if pane_ids.len() <= 1 {
            return self.pane_display_title(tab.focused_pane_id, cx);
        }
        let pane_titles: Vec<String> = pane_ids
            .iter()
            .map(|pid| self.pane_display_title(*pid, cx).to_string())
            .collect();
        SharedString::from(format_pane_collection_title(None, &pane_titles))
    }

    pub fn pane_session_kind(&self, pane_id: PaneId, cx: &gpui::App) -> SessionKind {
        if let Some(surface) = self.pane_surfaces.get(&pane_id) {
            match surface {
                PaneSurface::Agent(_) | PaneSurface::Kanban(_) => return SessionKind::Agent,
                PaneSurface::Diff(_)
                | PaneSurface::FileExplorer(_)
                | PaneSurface::DesignStudio(_)
                | PaneSurface::Whiteboard(_)
                | PaneSurface::ApiClient(_)
                | PaneSurface::DbClient(_)
                | PaneSurface::MarkdownEditor(_)
                | PaneSurface::Browser(_)
                | PaneSurface::SourceControl(_)
                | PaneSurface::CodeEditor(_)
                | PaneSurface::ProjectSearch(_)
                | PaneSurface::Inbox(_)
                | PaneSurface::Automations(_)
                | PaneSurface::SurfaceExtension(_) => {
                    return SessionKind::Editor;
                }
                PaneSurface::Terminal(_) => {
                    if let Some(session) = self.pane_sessions.get(&pane_id) {
                        return session.read(cx).kind;
                    }
                }
            }
        }
        match self.model.panes.get(&pane_id) {
            Some(PaneDescriptor::Agent { .. } | PaneDescriptor::Kanban { .. }) => {
                SessionKind::Agent
            }
            Some(
                PaneDescriptor::DiffView { .. }
                | PaneDescriptor::FileExplorer { .. }
                | PaneDescriptor::Worktrees { .. }
                | PaneDescriptor::DesignStudio { .. }
                | PaneDescriptor::Whiteboard { .. }
                | PaneDescriptor::ApiClient { .. }
                | PaneDescriptor::DbClient { .. }
                | PaneDescriptor::MarkdownEditor { .. }
                | PaneDescriptor::Browser { .. }
                | PaneDescriptor::SourceControl { .. }
                | PaneDescriptor::CodeEditor { .. }
                | PaneDescriptor::ProjectSearch { .. }
                | PaneDescriptor::Inbox { .. }
                | PaneDescriptor::Automations { .. }
                | PaneDescriptor::SurfaceExtension { .. },
            ) => SessionKind::Editor,
            _ => SessionKind::Shell,
        }
    }

    pub fn tab_session_kind(&self, tab: &Tab, cx: &gpui::App) -> SessionKind {
        self.pane_session_kind(tab.focused_pane_id, cx)
    }

    // ---- Native GPUI Drag-and-Drop Handlers ----

    pub fn update_pane_drop_target(
        &mut self,
        source: PaneId,
        target: Option<(PaneId, PaneDropZone)>,
        cx: &mut Context<Self>,
    ) {
        if self.dragged_pane_source != Some(source) || self.pane_drop_target != target {
            self.dragged_pane_source = Some(source);
            self.pane_drop_target = target;
            cx.notify();
        }
    }

    pub fn finish_pane_drop(
        &mut self,
        source: PaneId,
        target: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = self
            .pane_drop_target
            .and_then(|(target_id, zone)| {
                if target_id == target {
                    Some(zone)
                } else {
                    None
                }
            })
            .unwrap_or(PaneDropZone::Center);

        self.dragged_pane_source = None;
        self.pane_drop_target = None;

        if self.model.move_pane_in_active_tab(source, target, zone) {
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        } else {
            cx.notify();
        }
    }

    pub fn begin_split_resize(
        &mut self,
        split_id: SplitId,
        axis: SplitAxis,
        cx: &mut Context<Self>,
    ) {
        self.active_split_resize = Some((split_id, axis));
        cx.notify();
    }

    pub fn update_split_ratio_live(
        &mut self,
        split_id: SplitId,
        ratio: f32,
        cx: &mut Context<Self>,
    ) {
        if self.model.set_split_ratio(split_id, ratio) {
            cx.notify();
        }
    }

    // ---- Public Workspace Commands ----

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model.sidebar_visible = !self.model.sidebar_visible;
        if !self.model.sidebar_visible {
            // Exit sidebar rename/filter focus so keyboard is never trapped in hidden sidebar
            self.renaming_tab = None;
            self.sidebar_filter_open = false;
            if self.filter_input.read(cx).focus_handle(cx).is_focused(window)
                || self.rename_input.read(cx).focus_handle(cx).is_focused(window)
            {
                self.focus_active_terminal(window, cx);
            }
        }
        self.schedule_persist(cx);
        cx.notify();
    }

    pub fn spawn_new_tab_in_active_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let space_id = self.model.active_space_id;
        let cwd = if cx.global::<AppThemeState>().settings.inherit_cwd {
            Some(self.model.focused_pane_cwd())
        } else {
            None
        };
        self.spawn_new_tab_in_space(space_id, cwd, window, cx);
    }

    pub fn spawn_new_tab_in_space(
        &mut self,
        space_id: SpaceId,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.confirming_delete_space = None;
        if let Some((_tab_id, pane_id)) = self.model.create_tab(space_id, cwd) {
            self.ensure_pane_spawned(pane_id, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn spawn_new_agent_tab_in_active_space(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spawn_new_agent_tab_in_space(self.model.active_space_id, window, cx);
    }

    pub fn spawn_new_agent_tab_in_space(
        &mut self,
        space_id: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.confirming_delete_space = None;
        let cwd = self
            .model
            .space(space_id)
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        let desc = PaneDescriptor::Agent {
            cwd,
            backend: AgentBackend::Emu,
            mode: agent_cfg.default_mode,
            effort: agent_cfg.default_effort,
            session_id: None,
        };
        if let Some((_tab_id, pane_id)) = self.model.create_tab_with_pane(space_id, desc) {
            self.ensure_pane_spawned(pane_id, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn default_agent_backend(&self, cx: &Context<Self>) -> AgentBackend {
        resolve_default_backend(&cx.global::<AppThemeState>().settings.agent_config)
    }

    pub fn spawn_default_agent_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.default_agent_backend(cx);
        self.spawn_agent_pane(backend, window, cx);
    }

    pub fn spawn_agent_pane(
        &mut self,
        backend: AgentBackend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.model.focused_pane_cwd();
        self.spawn_agent_pane_with_prompt(backend, cwd, None, window, cx);
    }

    pub fn spawn_agent_pane_with_prompt(
        &mut self,
        _backend: AgentBackend,
        cwd: PathBuf,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let backend = AgentBackend::Emu;
        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        let desc = PaneDescriptor::Agent {
            cwd,
            backend,
            mode: agent_cfg.default_mode,
            effort: agent_cfg.default_effort,
            session_id: None,
        };
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            if let Some(prompt) = initial_prompt
                && let Some(PaneSurface::Agent(agent_view)) =
                    self.pane_surfaces.get(&new_pane).cloned()
            {
                agent_view.update(cx, |agent, cx| agent.send_initial_prompt(prompt, cx));
            }
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
            Some(new_pane)
        } else {
            None
        }
    }

    pub fn open_file_explorer_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::file_explorer(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn focus_git_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_inspector_non_toggling(InspectorKind::Scm, window, cx);
        if let Some(pid) = self.find_extension_pane_in_active_tab("builtin.scm")
            && let Some(PaneSurface::SourceControl(view)) = self.pane_surfaces.get(&pid)
        {
            view.update(cx, |panel, cx| panel.focus_worktrees(window, cx));
        }
    }

    fn preview_selected_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pid) = self.find_extension_pane_in_active_tab("builtin.scm") else {
            return false;
        };
        let Some(PaneSurface::SourceControl(view)) = self.pane_surfaces.get(&pid) else {
            return false;
        };
        self.open_git_preview(view.read(cx).repo_root.clone(), None, None, window, cx);
        true
    }

    pub fn open_kanban_pane_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::kanban(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_design_studio_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::design_studio(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_whiteboard_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::whiteboard(root_dir, None);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_api_client_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::api_client(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_db_client_pane_for_active(
        &mut self,
        initial_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::db_client(root_dir, initial_path);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    #[allow(dead_code)]
    pub fn open_sqlite_in_db_client(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        if let Some(tab) = self.model.active_tab() {
            for pid in tab.pane_ids() {
                if let Some(PaneSurface::DbClient(db)) = self.pane_surfaces.get(&pid).cloned() {
                    db.update(cx, |view, cx| view.open_sqlite_file(path, cx));
                    self.model.focus_pane(pid);
                    self.focus_active_terminal(window, cx);
                    return;
                }
            }
        }
        self.open_db_client_pane_for_active(Some(path), window, cx);
    }

    pub fn open_markdown_pane_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::markdown_editor(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn browser_bridge_for_scope(
        &mut self,
        scope: BrowserBridgeScope,
    ) -> Option<Arc<BrowserControlBridge>> {
        if let Some(existing) = self.browser_bridges.get(&scope) {
            return Some(Arc::clone(existing));
        }
        if let Ok(created) = BrowserControlBridge::start() {
            let arc = Arc::new(created);
            self.browser_bridges.insert(scope, Arc::clone(&arc));
            return Some(arc);
        }
        if self.browser_bridge.is_none() {
            self.browser_bridge = BrowserControlBridge::start().ok().map(Arc::new);
        }
        self.browser_bridge.clone()
    }

    fn browser_bridge_for_pane(&mut self, pane_id: PaneId) -> Option<Arc<BrowserControlBridge>> {
        if let Some((_, tab_id)) = self.model.find_pane_location(pane_id) {
            return self.browser_bridge_for_scope(BrowserBridgeScope::Tab(tab_id));
        }
        if self.browser_bridge.is_none() {
            self.browser_bridge = BrowserControlBridge::start().ok().map(Arc::new);
        }
        self.browser_bridge.clone()
    }

    fn active_browser_bridge_url(&self) -> Option<String> {
        if matches!(
            self.active_primary_view,
            Some(PrimaryViewKind::Browser | PrimaryViewKind::Agent)
        ) && let Some(bridge) = self
            .browser_bridges
            .get(&BrowserBridgeScope::PrimarySpace(self.model.active_space_id))
        {
            return Some(bridge.endpoint_url.clone());
        }
        if let Some(tab) = self.model.active_tab()
            && let Some(bridge) = self.browser_bridges.get(&BrowserBridgeScope::Tab(tab.id))
        {
            return Some(bridge.endpoint_url.clone());
        }
        self.browser_bridge
            .as_ref()
            .map(|b| b.endpoint_url.clone())
    }

    fn prune_unused_browser_bridges(&mut self) {
        self.browser_bridges.retain(|scope, _| match scope {
            BrowserBridgeScope::Tab(tid) => self
                .model
                .spaces
                .iter()
                .any(|s| s.tabs.iter().any(|t| t.id == *tid)),
            BrowserBridgeScope::PrimarySpace(sid) => self.model.space(*sid).is_some(),
        });
    }

    fn find_primary_agent_space(&self, pane_id: PaneId, cx: &gpui::App) -> Option<SpaceId> {
        self.primary_view_surfaces.iter().find_map(|((sid, kind), surface)| {
            if *kind == PrimaryViewKind::Agent
                && let PaneSurface::Agent(agent) = surface
                && agent.read(cx).pane_id == pane_id
            {
                Some(*sid)
            } else {
                None
            }
        })
    }

    pub fn open_browser_pane(
        &mut self,
        initial_url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_browser_pane_for_pane(None, initial_url, true, window, cx);
    }

    fn open_browser_pane_for_pane(
        &mut self,
        source_pane_id: Option<PaneId>,
        initial_url: Option<String>,
        user_initiated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 1. If triggered by a specific pane belonging to a workspace tab, strictly scope
        //    browser reuse/creation to that exact tab so agents in separate tabs/spaces
        //    never hijack each other's browser.
        if let Some(src_pid) = source_pane_id {
            if let Some((space_id, tab_id)) = self.model.find_pane_location(src_pid) {
                let is_active_tab = self.model.active_space_id == space_id
                    && self.model.active_tab().map(|t| t.id) == Some(tab_id);
                let existing_browser = self
                    .model
                    .space(space_id)
                    .and_then(|s| s.tabs.iter().find(|t| t.id == tab_id))
                    .and_then(|tab| {
                        tab.pane_ids().into_iter().find_map(|pid| {
                            if let Some(PaneSurface::Browser(browser)) =
                                self.pane_surfaces.get(&pid).cloned()
                            {
                                Some((pid, browser))
                            } else {
                                None
                            }
                        })
                    });

                if let Some((browser_pid, browser)) = existing_browser {
                    if let Some(url) = initial_url {
                        browser.update(cx, |view, cx| view.navigate_in_window(url, window, cx));
                    }
                    if is_active_tab && user_initiated {
                        self.overlay = OverlayKind::None;
                        self.active_primary_view = None;
                        self.model.focus_pane(browser_pid);
                        self.focus_active_terminal(window, cx);
                    }
                    cx.notify();
                    return;
                }

                let root_dir = self
                    .model
                    .space(space_id)
                    .map(|s| s.root_dir.clone())
                    .unwrap_or_else(|| self.model.focused_pane_cwd());
                let desc = PaneDescriptor::browser(root_dir, initial_url);
                if let Some(new_pane) = self.model.split_pane_in_tab_with(
                    space_id,
                    tab_id,
                    Some(src_pid),
                    SplitAxis::Horizontal,
                    desc,
                ) {
                    self.ensure_pane_spawned(new_pane, window, cx);
                    if is_active_tab {
                        if user_initiated {
                            self.overlay = OverlayKind::None;
                            self.active_primary_view = None;
                            self.model.focus_pane(new_pane);
                            self.focus_active_terminal(window, cx);
                        }
                    } else if let Some(PaneSurface::Browser(browser)) =
                        self.pane_surfaces.get(&new_pane).cloned()
                    {
                        browser.update(cx, |bv, cx| bv.set_host_visible(false, cx));
                    }
                    self.schedule_persist(cx);
                    cx.notify();
                }
                return;
            }

            // 2. If triggered by a Tier 1 Primary Agent view, attach/navigate that space's
            //    own Primary Browser (sharing `PrimarySpace(space_id)`'s isolated bridge).
            if let Some(space_id) = self.find_primary_agent_space(src_pid, cx) {
                self.ensure_primary_view_spawned(space_id, &PrimaryViewKind::Browser, window, cx);
                if let Some(PaneSurface::Browser(browser)) = self
                    .primary_view_surfaces
                    .get(&(space_id, PrimaryViewKind::Browser))
                    .cloned()
                {
                    if let Some(url) = initial_url {
                        browser.update(cx, |view, cx| view.navigate_in_window(url, window, cx));
                    }
                    let should_reveal = user_initiated && self.model.active_space_id == space_id;
                    if should_reveal {
                        self.overlay = OverlayKind::None;
                        self.active_primary_view = Some(PrimaryViewKind::Browser);
                    } else if self.active_primary_view != Some(PrimaryViewKind::Browser)
                        || self.model.active_space_id != space_id
                    {
                        browser.update(cx, |bv, cx| bv.set_host_visible(false, cx));
                    }
                    cx.notify();
                }
                return;
            }
        }

        // 3. Fallback (no source pane ID — user shortcut, command palette, or external CLI):
        //    reuse an existing Browser pane in the active tab or split the active tab.
        if user_initiated {
            self.overlay = OverlayKind::None;
            self.active_primary_view = None;
        }
        if let Some(tab) = self.model.active_tab() {
            for pid in tab.pane_ids() {
                if let Some(PaneSurface::Browser(browser)) = self.pane_surfaces.get(&pid).cloned() {
                    if let Some(url) = initial_url {
                        browser.update(cx, |view, cx| view.navigate_in_window(url, window, cx));
                    }
                    if user_initiated {
                        self.model.focus_pane(pid);
                        self.focus_active_terminal(window, cx);
                    }
                    return;
                }
            }
        }
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::browser(root_dir, initial_url);
        let prev_focused = self.model.active_tab().map(|t| t.focused_pane_id);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            if user_initiated {
                self.focus_active_terminal(window, cx);
            } else if let Some(prev) = prev_focused {
                self.model.focus_pane(prev);
            }
            self.schedule_persist(cx);
        }
    }

    pub fn open_scm_pane_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo_root = self
            .model
            .active_space()
            .and_then(|space| space.git.as_ref())
            .map(|git| git.repo_root.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        self.open_scm_pane(repo_root, window, cx);
    }

    pub fn open_scm_pane(
        &mut self,
        repo_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let desc = PaneDescriptor::source_control(repo_root);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_file_in_code_editor(
        &mut self,
        file_path: PathBuf,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        // Reuse an existing CodeEditor pane in the active tab if one is already open
        if let Some(tab) = self.model.active_tab() {
            for pid in tab.pane_ids() {
                if let Some(PaneSurface::CodeEditor(ed)) = self.pane_surfaces.get(&pid).cloned() {
                    ed.update(cx, |view, cx| view.open_file(file_path, line, cx));
                    self.model.focus_pane(pid);
                    self.focus_active_terminal(window, cx);
                    return;
                }
            }
        }
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::code_editor(root_dir, Some(file_path), line);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_code_editor_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::code_editor(root_dir, None, None);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_project_search_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::project_search(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub(crate) fn open_notification_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_primary_view_non_toggling(PrimaryViewKind::Inbox, window, cx);
        let key = (self.model.active_space_id, PrimaryViewKind::Inbox);
        if let Some(PaneSurface::Inbox(view)) = self.primary_view_surfaces.get(&key) {
            view.update(cx, |inbox, cx| inbox.show_notifications(cx));
        }
    }

    pub fn open_inbox_pane_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::inbox(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn open_automations_pane_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::automations(root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn pane_matches_extension(desc: &PaneDescriptor, extension_id: &str) -> bool {
        match extension_id {
            "builtin.agent" => matches!(desc, PaneDescriptor::Agent { .. }),
            "builtin.browser" => matches!(desc, PaneDescriptor::Browser { .. }),
            "builtin.editor" => matches!(desc, PaneDescriptor::CodeEditor { .. }),
            "builtin.search" => matches!(desc, PaneDescriptor::ProjectSearch { .. }),
            "builtin.scm" | "builtin.worktrees" => matches!(
                desc, PaneDescriptor::SourceControl { .. } | PaneDescriptor::Worktrees { .. }
            ),
            "builtin.files" => matches!(desc, PaneDescriptor::FileExplorer { .. }),
            "builtin.diff" => matches!(desc, PaneDescriptor::DiffView { .. }),
            "builtin.kanban" => matches!(desc, PaneDescriptor::Kanban { .. }),
            "builtin.designs" => matches!(desc, PaneDescriptor::DesignStudio { .. }),
            "builtin.whiteboard" => matches!(desc, PaneDescriptor::Whiteboard { .. }),
            "builtin.api-client" => matches!(desc, PaneDescriptor::ApiClient { .. }),
            "builtin.db-client" => matches!(desc, PaneDescriptor::DbClient { .. }),
            "builtin.markdown" => matches!(desc, PaneDescriptor::MarkdownEditor { .. }),
            "builtin.inbox" => matches!(desc, PaneDescriptor::Inbox { .. }),
            "builtin.automations" => matches!(desc, PaneDescriptor::Automations { .. }),
            other => matches!(
                desc,
                PaneDescriptor::SurfaceExtension {
                    extension_id: id,
                    ..
                } if id == other
            ),
        }
    }

    pub fn find_extension_pane_in_active_tab(&self, extension_id: &str) -> Option<PaneId> {
        let tab = self.model.active_tab()?;
        for pid in tab.pane_ids() {
            if let Some(desc) = self.model.panes.get(&pid)
                && Self::pane_matches_extension(desc, extension_id)
            {
                return Some(pid);
            }
        }
        None
    }

    pub fn is_extension_open_in_active_tab(&self, extension_id: &str) -> bool {
        self.find_extension_pane_in_active_tab(extension_id)
            .is_some()
    }

    /// Unified 3-Tier navigation controller used by Sidebar, Titlebar, Shortcuts, Command Palette,
    /// and the empty Launchpad:
    /// - Tier 1 (`Inbox`, `Notes`, `Automations`, `Kanban`, `DesignStudio`, `Whiteboard`, `ApiClient`, `DbClient`): replaces the full canvas
    ///   while keeping live split tabs untouched underneath (unless `force_split` via Option+Click).
    /// - Tier 2 (`Files`, `Scm`, `Search`, `Diff`): swaps cleanly inside a single
    ///   auto-sized right inspector panel (~35% width), or toggles closed on repeat click.
    /// - Tier 3 (`Agent`, `CodeEditor`, `Browser`, external TSP extensions): toggles/focuses
    ///   in the active tab with automatic `1/N` equal-width split rebalancing.
    pub fn activate_extension(
        &mut self,
        extension_id: &str,
        force_split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(extension_id, "builtin.scm" | "builtin.worktrees" | "builtin.diff")
            && cx.global::<AppThemeState>().settings.disabled_extensions.iter().any(|id| id == "builtin.scm")
        {
            return;
        }
        self.confirming_delete_space = None;
        if !force_split {
            if extension_id == "builtin.worktrees" {
                self.focus_git_worktrees(window, cx);
                return;
            }
            if let Some(kind) = PrimaryViewKind::from_extension_id(extension_id) {
                self.toggle_or_open_primary_view(kind, window, cx);
                return;
            }
            if let Some(inspector) = InspectorKind::from_extension_id(extension_id) {
                self.toggle_or_swap_inspector(inspector, window, cx);
                return;
            }
        }
        self.active_primary_view = None;
        self.maximized_pane = None;
        if force_split {
            self.open_extension_pane(extension_id, window, cx);
        } else {
            self.toggle_or_open_extension_pane(extension_id, window, cx);
        }
    }

    /// Activates any sidebar Activity Rail app (built-in OR user-added extension) full-pane
    /// by default, keeping all live Workspace tabs untouched underneath (⌥+Click splits instead).
    pub fn activate_rail_extension(
        &mut self,
        extension_id: &str,
        force_split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirming_delete_space = None;
        if matches!(extension_id, "builtin.scm" | "builtin.worktrees") {
            self.activate_extension(extension_id, force_split, window, cx);
            return;
        }
        if !force_split {
            let kind = PrimaryViewKind::from_rail_extension_id(extension_id);
            self.toggle_or_open_primary_view(kind, window, cx);
            return;
        }
        self.activate_extension(extension_id, true, window, cx);
    }

    pub fn toggle_or_open_primary_view(
        &mut self,
        kind: PrimaryViewKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_tab = None;
        self.overlay = OverlayKind::None;
        self.confirming_delete_space = None;
        if self.pane_launcher_popup.get().is_some() {
            bezel::ui::popover::close_popup(self, cx, |v| &mut v.pane_launcher_popup);
        }

        if self.active_primary_view.as_ref() == Some(&kind) {
            self.exit_primary_view(window, cx);
            return;
        }

        let space_id = self.model.active_space_id;
        self.ensure_primary_view_spawned(space_id, &kind, window, cx);
        if !self.primary_view_surfaces.contains_key(&(space_id, kind.clone())) {
            return;
        }
        if kind == PrimaryViewKind::Inbox {
            self.sync_all_inbox_views(cx);
        }
        self.focus_primary_view(space_id, &kind, window, cx);
        self.active_primary_view = Some(kind);
        cx.notify();
    }

    pub fn exit_primary_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_primary_view.take().is_some() {
            self.focus_active_terminal(window, cx);
            cx.notify();
        }
    }

    fn ensure_primary_view_spawned(
        &mut self,
        space_id: SpaceId,
        kind: &PrimaryViewKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.primary_view_surfaces.contains_key(&(space_id, kind.clone())) {
            return;
        }
        let space = self.model.space(space_id);
        let root_dir = space
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let repo_root = space
            .and_then(|s| s.git.as_ref())
            .map(|g| g.repo_root.clone())
            .unwrap_or_else(|| root_dir.clone());
        let space_name = space
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Workspace".to_string());
        let initial_tasks = space.map(|s| s.tasks.clone()).unwrap_or_default();
        let initial_sync = space.map(|s| s.kanban_sync.clone()).unwrap_or_default();
        let synthetic_pane_id = PaneId::new();

        let spawned: Option<(PaneSurface, Subscription)> = match kind {
            PrimaryViewKind::Inbox => {
                let initial_feed = self.collect_inbox_live_feed(cx);
                let view =
                    cx.new(|cx| InboxView::new(synthetic_pane_id, root_dir, initial_feed, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_inbox_event);
                Some((PaneSurface::Inbox(view), sub))
            }
            PrimaryViewKind::Notes => {
                let view = cx
                    .new(|cx| MarkdownEditorView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_markdown_event);
                Some((PaneSurface::MarkdownEditor(view), sub))
            }
            PrimaryViewKind::Automations => {
                let view =
                    cx.new(|cx| AutomationsView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_automations_event);
                Some((PaneSurface::Automations(view), sub))
            }
            PrimaryViewKind::Kanban => {
                let initial_running = self.collect_running_agent_panes(cx);
                let view = cx.new(|cx| {
                    KanbanView::new(
                        synthetic_pane_id,
                        space_id,
                        space_name,
                        initial_tasks,
                        initial_sync,
                        window,
                        cx,
                    )
                });
                view.update(cx, |kb, cx| kb.set_running_panes(initial_running, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_kanban_event);
                Some((PaneSurface::Kanban(view), sub))
            }
            PrimaryViewKind::DesignStudio => {
                let view =
                    cx.new(|cx| DesignStudioView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_design_event);
                Some((PaneSurface::DesignStudio(view), sub))
            }
            PrimaryViewKind::Whiteboard => {
                let agent_config = cx.global::<AppThemeState>().settings.agent_config.clone();
                let view = cx.new(|cx| {
                    WhiteboardView::new(root_dir, None, agent_config, window, cx)
                });
                let sub = cx.subscribe_in(&view, window, Self::on_whiteboard_event);
                Some((PaneSurface::Whiteboard(view), sub))
            }
            PrimaryViewKind::ApiClient => {
                let view =
                    cx.new(|cx| ApiClientView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_api_client_event);
                Some((PaneSurface::ApiClient(view), sub))
            }
            PrimaryViewKind::DbClient => {
                let view =
                    cx.new(|cx| DbClientView::new(synthetic_pane_id, root_dir, None, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_db_client_event);
                Some((PaneSurface::DbClient(view), sub))
            }
            PrimaryViewKind::Agent => {
                let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
                let bridge =
                    self.browser_bridge_for_scope(BrowserBridgeScope::PrimarySpace(space_id));
                let app_bridge = self.app_bridge.clone();
                let view = cx.new(|cx| {
                    let mut v = AgentView::new(
                        synthetic_pane_id,
                        root_dir,
                        AgentBackend::Emu,
                        agent_cfg.default_mode,
                        agent_cfg.default_effort,
                        None,
                        window,
                        cx,
                    );
                    if let Some(b) = bridge {
                        v.set_browser_bridge(b);
                    }
                    if let Some(ab) = app_bridge {
                        v.set_app_bridge(ab);
                    }
                    v
                });
                let sub = cx.subscribe_in(&view, window, Self::on_agent_view_event);
                Some((PaneSurface::Agent(view), sub))
            }
            PrimaryViewKind::Browser => self
                .browser_bridge_for_scope(BrowserBridgeScope::PrimarySpace(space_id))
                .map(|bridge| {
                    let view = cx.new(|cx| {
                        BrowserView::new(synthetic_pane_id, root_dir, bridge, None, window, cx)
                    });
                    let sub = cx.subscribe_in(&view, window, Self::on_browser_event);
                    (PaneSurface::Browser(view), sub)
                }),
            PrimaryViewKind::CodeEditor => {
                let view = cx.new(|cx| {
                    CodeEditorView::new(synthetic_pane_id, root_dir, None, None, window, cx)
                });
                let sub = cx.subscribe_in(&view, window, Self::on_code_editor_event);
                Some((PaneSurface::CodeEditor(view), sub))
            }
            PrimaryViewKind::Files => {
                let view =
                    cx.new(|cx| FileExplorerView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_file_explorer_event);
                Some((PaneSurface::FileExplorer(view), sub))
            }
            PrimaryViewKind::SourceControl => {
                let view = cx.new(|cx| ScmView::new(synthetic_pane_id, repo_root, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_scm_event);
                Some((PaneSurface::SourceControl(view), sub))
            }
            PrimaryViewKind::ProjectSearch => {
                let view =
                    cx.new(|cx| ProjectSearchView::new(synthetic_pane_id, root_dir, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_project_search_event);
                Some((PaneSurface::ProjectSearch(view), sub))
            }
            PrimaryViewKind::Diff => {
                let view = cx.new(|cx| DiffView::new(synthetic_pane_id, repo_root, window, cx));
                let sub = cx.subscribe_in(&view, window, Self::on_diff_view_event);
                Some((PaneSurface::Diff(view), sub))
            }
            PrimaryViewKind::External(extension_id) => {
                self.extension_registry.get(extension_id).cloned().map(|manifest| {
                    let view = cx.new(|cx| {
                        SurfaceView::new(synthetic_pane_id, manifest, root_dir, cx)
                    });
                    let sub = cx.subscribe_in(&view, window, Self::on_surface_event);
                    (PaneSurface::SurfaceExtension(view), sub)
                })
            }
        };

        if let Some((surface, sub)) = spawned {
            self.primary_view_surfaces
                .insert((space_id, kind.clone()), surface);
            self.primary_view_subscriptions
                .insert((space_id, kind.clone()), vec![sub]);
        }
    }

    fn focus_primary_view(
        &self,
        space_id: SpaceId,
        kind: &PrimaryViewKind,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        crate::macos_webview::focus_parent_window_view(window);
        if let Some(surface) = self.primary_view_surfaces.get(&(space_id, kind.clone())) {
            if let PaneSurface::Whiteboard(v) = surface {
                v.read(cx).focus(window);
                return;
            }
            if let PaneSurface::DbClient(v) = surface {
                v.update(cx, |db, cx| db.focus_view(window, cx));
                return;
            }
            if let PaneSurface::Agent(v) = surface {
                v.update(cx, |agent, cx| agent.focus_composer(window, cx));
                return;
            }
            if let PaneSurface::ProjectSearch(v) = surface {
                v.update(cx, |s, cx| s.focus_query(window, cx));
                return;
            }
            let handle = match surface {
                PaneSurface::Inbox(v) => v.read(cx).focus_handle(cx),
                PaneSurface::MarkdownEditor(v) => v.read(cx).focus_handle(cx),
                PaneSurface::Automations(v) => v.read(cx).focus_handle(cx),
                PaneSurface::Kanban(v) => v.read(cx).focus_handle(cx),
                PaneSurface::DesignStudio(v) => v.read(cx).focus_handle(cx),
                PaneSurface::ApiClient(v) => v.read(cx).focus_handle(cx),
                PaneSurface::Browser(v) => v.read(cx).focus_handle.clone(),
                PaneSurface::CodeEditor(v) => v.read(cx).focus_handle.clone(),
                PaneSurface::FileExplorer(v) => v.read(cx).focus_handle.clone(),
                PaneSurface::SourceControl(v) => v.read(cx).focus_handle.clone(),
                PaneSurface::Diff(v) => v.read(cx).focus_handle.clone(),
                PaneSurface::SurfaceExtension(v) => v.read(cx).focus_handle.clone(),
                _ => self.focus_handle.clone(),
            };
            window.focus(&handle, cx);
        }
    }

    fn descriptor_for_inspector(&self, kind: InspectorKind) -> PaneDescriptor {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let repo_root = self
            .model
            .active_space()
            .and_then(|s| s.git.as_ref())
            .map(|g| g.repo_root.clone())
            .unwrap_or_else(|| root_dir.clone());
        match kind {
            InspectorKind::Files => PaneDescriptor::file_explorer(root_dir),
            InspectorKind::Scm => PaneDescriptor::source_control(repo_root),
            InspectorKind::Search => PaneDescriptor::project_search(root_dir),
            InspectorKind::Diff => PaneDescriptor::diff_view(repo_root),
        }
    }

    /// Toggles, swaps in-place, or opens a single right-side Inspector pane (~35% width)
    /// so utility panels never pile up infinitely to the right.
    pub fn toggle_or_swap_inspector(
        &mut self,
        kind: InspectorKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.renaming_tab = None;
        self.overlay = OverlayKind::None;

        if kind == InspectorKind::Diff && self.preview_selected_worktree(window, cx) {
            return;
        }
        let existing = self.model.active_tab().and_then(|tab| {
            let pane_count = tab.pane_ids().len();
            for pid in tab.pane_ids() {
                if let Some(desc) = self.model.panes.get(&pid)
                    && let Some(existing_kind) = InspectorKind::from_descriptor(desc)
                    && (existing_kind != InspectorKind::Diff
                        || (kind != InspectorKind::Scm
                            && !matches!(self.pane_surfaces.get(&pid), Some(PaneSurface::Diff(v)) if v.read(cx).git_preview)))
                {
                    return Some((pid, existing_kind, pane_count));
                }
            }
            None
        });

        if let Some((existing_pid, existing_kind, pane_count)) = existing {
            if existing_kind == kind {
                if pane_count > 1 {
                    self.close_specific_pane(existing_pid, window, cx);
                } else {
                    self.model.focus_pane(existing_pid);
                    self.focus_active_terminal(window, cx);
                    cx.notify();
                }
                return;
            }
            let new_desc = self.descriptor_for_inspector(kind);
            if let Some(new_pid) = self.model.replace_pane_descriptor(existing_pid, new_desc) {
                self.drop_panes(&[existing_pid], cx);
                self.ensure_pane_spawned(new_pid, window, cx);
                self.model.focus_pane(new_pid);
                self.focus_active_terminal(window, cx);
                self.schedule_persist(cx);
                return;
            }
        }

        let new_desc = self.descriptor_for_inspector(kind);
        if let Some(new_pid) = self.model.split_root_right_with(new_desc, 0.65) {
            self.ensure_pane_spawned(new_pid, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn toggle_maximize_pane(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.maximized_pane == Some(pane_id) {
            self.maximized_pane = None;
            self.focus_active_terminal(window, cx);
        } else {
            let active_pane_count = self
                .model
                .active_tab()
                .map(|tab| tab.pane_ids().len())
                .unwrap_or(0);
            if active_pane_count <= 1 {
                self.maximized_pane = None;
                self.focus_active_terminal(window, cx);
                cx.notify();
                return;
            }
            self.maximized_pane = Some(pane_id);
            self.model.focus_pane(pane_id);
            self.activity.mark_focused(pane_id);
            self.sync_active_pane_flags(cx);
            self.focus_active_terminal(window, cx);
        }
        cx.notify();
    }

    pub fn request_delete_space(&mut self, space_id: SpaceId, cx: &mut Context<Self>) {
        self.confirming_delete_space = Some(space_id);
        cx.notify();
    }

    pub fn confirm_delete_space(
        &mut self,
        space_id: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirming_delete_space = None;
        self.delete_space(space_id, window, cx);
    }

    /// Toggles or focuses an extension pane inside the active tab without spawning duplicate
    /// splits or extra tabs:
    /// - If already open (with another pane present), focuses or closes it cleanly.
    /// - If not open yet, opens it cleanly in the active tab with `1/N` auto-rebalancing.
    pub fn toggle_or_open_extension_pane(
        &mut self,
        extension_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        if let Some(existing_pane) = self.find_extension_pane_in_active_tab(extension_id) {
            let (is_focused, pane_count) = self
                .model
                .active_tab()
                .map(|tab| (tab.focused_pane_id == existing_pane, tab.pane_ids().len()))
                .unwrap_or((false, 0));
            if is_focused && pane_count > 1 {
                self.close_specific_pane(existing_pane, window, cx);
            } else {
                self.model.focus_pane(existing_pane);
                self.activity.mark_focused(existing_pane);
                self.sync_active_pane_flags(cx);
                self.focus_active_terminal(window, cx);
                cx.notify();
            }
            return;
        }
        self.open_extension_pane(extension_id, window, cx);
    }

    pub fn open_extension_pane(
        &mut self,
        extension_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(manifest) = self.extension_registry.get(extension_id).cloned() else {
            return;
        };
        if let Some(builtin) = manifest.builtin() {
            match builtin {
                BuiltinExtension::Agent => self.spawn_default_agent_pane(window, cx),
                BuiltinExtension::Browser => self.open_browser_pane(None, window, cx),
                BuiltinExtension::Editor => self.open_code_editor_pane_for_active(window, cx),
                BuiltinExtension::Search => self.open_project_search_pane_for_active(window, cx),
                BuiltinExtension::Scm => self.open_scm_pane_for_active(window, cx),
                BuiltinExtension::Files => self.open_file_explorer_pane_for_active(window, cx),
                BuiltinExtension::Diff => self.open_diff_pane_for_active(window, cx),
                BuiltinExtension::Worktrees => self.open_scm_pane_for_active(window, cx),
                BuiltinExtension::Kanban => self.open_kanban_pane_for_active(window, cx),
                BuiltinExtension::Designs => self.open_design_studio_pane_for_active(window, cx),
                BuiltinExtension::Whiteboard => self.open_whiteboard_pane_for_active(window, cx),
                BuiltinExtension::ApiClient => self.open_api_client_pane_for_active(window, cx),
                BuiltinExtension::DbClient => self.open_db_client_pane_for_active(None, window, cx),
                BuiltinExtension::Markdown => self.open_markdown_pane_for_active(window, cx),
                BuiltinExtension::Inbox => self.open_inbox_pane_for_active(window, cx),
                BuiltinExtension::Automations => self.open_automations_pane_for_active(window, cx),
            }
            return;
        }
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let desc = PaneDescriptor::surface_extension(manifest.id, root_dir);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        let root = self.model.active_space().map(|s| s.root_dir.clone());
        self.extension_registry = ExtensionRegistry::discover(root.as_deref());
        let ext_count = self.extension_registry.externals().count();
        self.extension_notice = Some(format!(
            "Loaded {} built-in and {} external extension(s)",
            BuiltinExtension::ALL.len(),
            ext_count
        ));
        cx.notify();
    }

    pub fn scaffold_sample_extension_action(&mut self, cx: &mut Context<Self>) {
        match scaffold_sample_extension() {
            Ok(path) => {
                let root = self.model.active_space().map(|s| s.root_dir.clone());
                self.extension_registry = ExtensionRegistry::discover(root.as_deref());
                self.extension_notice = Some(format!(
                    "Created sample TSP extension at {}",
                    path.display()
                ));
            }
            Err(err) => {
                self.extension_notice = Some(format!("Failed to create sample extension: {err}"));
            }
        }
        cx.notify();
    }

    pub fn open_diff_pane_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo_root = self
            .model
            .active_space()
            .and_then(|space| space.git.as_ref())
            .map(|git| git.repo_root.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        self.open_diff_pane(repo_root, window, cx);
    }

    pub fn open_diff_pane(
        &mut self,
        repo_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let desc = PaneDescriptor::diff_view(repo_root);
        if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc)
        {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn split_focused_pane(
        &mut self,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.confirming_delete_space = None;
        let cwd = if cx.global::<AppThemeState>().settings.inherit_cwd {
            None
        } else {
            self.model.active_space().map(|space| space.root_dir.clone())
        };
        if let Some(new_pane) = self.model.split_active_pane(axis, cwd) {
            self.ensure_pane_spawned(new_pane, window, cx);
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn close_focused_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.model.focused_pane_id() {
            self.close_specific_pane(pane_id, window, cx);
        }
    }

    pub fn close_specific_pane(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.maximized_pane == Some(pane_id) {
            self.maximized_pane = None;
        }
        if let Some((removed, spawned)) = self.model.close_pane(pane_id) {
            let active_pane_count = self
                .model
                .active_tab()
                .map(|tab| tab.pane_ids().len())
                .unwrap_or(0);
            if active_pane_count <= 1 {
                self.maximized_pane = None;
            }
            self.drop_panes(&removed, cx);
            self.prune_unused_browser_bridges();
            if let Some((_, new_pane_id)) = spawned {
                self.ensure_pane_spawned(new_pane_id, window, cx);
            }
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn close_tab(
        &mut self,
        space_id: SpaceId,
        tab_id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_primary_view = None;
        if let Some((removed, spawned)) = self.model.close_tab(space_id, tab_id) {
            self.collapsed_pane_groups.remove(&tab_id);
            self.mru_tabs
                .retain(|&(sid, tid)| !(sid == space_id && tid == tab_id));
            if let Some(max_id) = self.maximized_pane
                && removed.contains(&max_id)
            {
                self.maximized_pane = None;
            }
            self.drop_panes(&removed, cx);
            self.prune_unused_browser_bridges();
            if let Some((_, new_pane_id)) = spawned {
                self.ensure_pane_spawned(new_pane_id, window, cx);
            }
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn record_active_tab_mru(&mut self) {
        self.prune_mru_tabs();
        let space_id = self.model.active_space_id;
        if let Some(tab_id) = self.model.active_tab().map(|tab| tab.id) {
            record_mru_tab(&mut self.mru_tabs, space_id, tab_id);
        }
    }

    fn prune_mru_tabs(&mut self) {
        self.mru_tabs.retain(|&(sid, tid)| {
            self.model
                .space(sid)
                .is_some_and(|space| space.tabs.iter().any(|tab| tab.id == tid))
        });
    }

    pub fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.model.active_space() else {
            return;
        };
        let space_id = space.id;
        if let Some(next_tab_id) = next_cycle_tab_id(space, delta) {
            self.select_tab(space_id, next_tab_id, window, cx);
        } else if self.active_primary_view.is_some() {
            self.exit_primary_view(window, cx);
        }
    }

    pub fn mru_switch_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.record_active_tab_mru();
        if let Some((space_id, tab_id)) = resolve_mru_target(&self.mru_tabs, &self.model) {
            self.select_tab(space_id, tab_id, window, cx);
        } else if self.active_primary_view.is_some() {
            self.exit_primary_view(window, cx);
        }
    }

    fn active_space_ssh_host(&self) -> Option<String> {
        let space = self.model.active_space()?;
        if let Some(pane_id) = self.model.focused_pane_id()
            && let Some(PaneDescriptor::Terminal {
                command: Some(cmd), ..
            }) = self.model.panes.get(&pane_id)
            && let Some(host) = extract_ssh_host(cmd)
        {
            return Some(host);
        }
        for tab in &space.tabs {
            for pane_id in tab.pane_ids() {
                if let Some(PaneDescriptor::Terminal {
                    command: Some(cmd), ..
                }) = self.model.panes.get(&pane_id)
                    && let Some(host) = extract_ssh_host(cmd)
                {
                    return Some(host);
                }
            }
        }
        space
            .name
            .strip_prefix("ssh:")
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .map(ToOwned::to_owned)
    }

    fn collect_attention_and_working_panes(&self) -> (Vec<PaneId>, Vec<PaneId>, Vec<PaneId>) {
        let mut attention = Vec::new();
        let mut working = Vec::new();
        let mut agents = Vec::new();
        for space in &self.model.spaces {
            for tab in &space.tabs {
                for pane_id in tab.pane_ids() {
                    match self.activity.pane_state(pane_id) {
                        ActivityState::NeedsAttention { .. } => attention.push(pane_id),
                        ActivityState::Working => working.push(pane_id),
                        ActivityState::Idle | ActivityState::Exited(_) => {}
                    }
                    if matches!(self.model.panes.get(&pane_id), Some(PaneDescriptor::Agent { .. })) {
                        agents.push(pane_id);
                    }
                }
            }
        }
        (attention, working, agents)
    }

    pub fn jump_to_next_attention_or_working_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (attention, working, agents) = self.collect_attention_and_working_panes();
        let focused = self.model.focused_pane_id();

        let pick_next = |candidates: &[PaneId]| -> Option<PaneId> {
            if candidates.is_empty() {
                return None;
            }
            if let Some(current) = focused
                && let Some(pos) = candidates.iter().position(|&pid| pid == current)
            {
                return Some(candidates[(pos + 1) % candidates.len()]);
            }
            candidates.first().copied()
        };

        if let Some(target) = pick_next(&attention)
            .or_else(|| pick_next(&working))
            .or_else(|| {
                self.activity
                    .notifications()
                    .iter()
                    .find(|n| !n.read && self.model.panes.contains_key(&n.pane_id))
                    .map(|n| n.pane_id)
            })
            .or_else(|| pick_next(&agents))
        {
            self.jump_to_pane(target, window, cx);
        } else if self.activity.unread_count() > 0 {
            self.toggle_notifications(window, cx);
        }
    }

    pub fn select_tab(
        &mut self,
        space_id: SpaceId,
        tab_id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.select_tab(space_id, tab_id) {
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.confirming_delete_space = None;
            self.focus_active_terminal(window, cx);
            self.refresh_titlebar_diff_stats(cx);
            self.schedule_persist(cx);
        }
    }

    pub fn select_tab_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.select_tab_by_index(index).is_some() {
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn select_space_from_titlebar(
        &mut self,
        space_id: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirming_delete_space = None;
        if self.renaming_tab.is_some() {
            self.renaming_tab = None;
        }
        if self.model.active_space_id == space_id {
            if self.active_primary_view.is_some() {
                self.exit_primary_view(window, cx);
            } else {
                cx.notify();
            }
            return;
        }
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.model.select_space(space_id);
        self.ensure_active_tab_panes_spawned(window, cx);
        self.focus_active_terminal(window, cx);
        self.refresh_titlebar_diff_stats(cx);
        self.schedule_persist(cx);
        cx.notify();
    }

    pub fn toggle_pane_group_expanded(&mut self, tab_id: TabId, cx: &mut Context<Self>) {
        if !self.collapsed_pane_groups.remove(&tab_id) {
            self.collapsed_pane_groups.insert(tab_id);
        }
        cx.notify();
    }

    pub fn toggle_sidebar_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_query = !self.filter_input.read(cx).value().trim().is_empty();
        if self.sidebar_filter_open && !has_query {
            self.sidebar_filter_open = false;
            self.focus_active_terminal(window, cx);
        } else {
            self.sidebar_filter_open = true;
            let focus = self.filter_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub fn delete_space(&mut self, space_id: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming_delete_space = None;
        if let Some(removed) = self.model.delete_space(space_id) {
            self.mru_tabs.retain(|&(sid, _)| sid != space_id);
            let removed_design_views: Vec<Entity<DesignStudioView>> = self
                .primary_view_surfaces
                .iter()
                .filter_map(|((sid, _), surface)| match surface {
                    PaneSurface::DesignStudio(view) if *sid == space_id => Some(view.clone()),
                    _ => None,
                })
                .collect();
            for view in removed_design_views {
                view.update(cx, |dv, cx| dv.set_host_visible(false, cx));
            }
            let removed_browser_views: Vec<Entity<BrowserView>> = self
                .primary_view_surfaces
                .iter()
                .filter_map(|((sid, _), surface)| match surface {
                    PaneSurface::Browser(view) if *sid == space_id => Some(view.clone()),
                    _ => None,
                })
                .collect();
            for view in removed_browser_views {
                view.update(cx, |bv, _cx| bv.detach_host());
            }
            let removed_agent_views: Vec<Entity<AgentView>> = self
                .primary_view_surfaces
                .iter()
                .filter_map(|((sid, _), surface)| match surface {
                    PaneSurface::Agent(view) if *sid == space_id => Some(view.clone()),
                    _ => None,
                })
                .collect();
            for view in removed_agent_views {
                view.read(cx).flush_history();
                view.read(cx).stop();
            }
            self.primary_view_surfaces.retain(|(sid, _), _| *sid != space_id);
            self.primary_view_subscriptions
                .retain(|(sid, _), _| *sid != space_id);
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.drop_panes(&removed, cx);
            self.prune_unused_browser_bridges();
            self.focus_active_terminal(window, cx);
            self.refresh_titlebar_diff_stats(cx);
            self.schedule_persist(cx);
        }
    }

    pub fn jump_to_pane(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.active_primary_view = None;
        self.confirming_delete_space = None;
        if self.maximized_pane != Some(pane_id) {
            self.maximized_pane = None;
        }
        if self.model.focus_pane(pane_id) {
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    fn current_canvas_rect(&self) -> Rect {
        self.canvas_bounds
            .get()
            .map(|bounds| {
                Rect::new(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                )
            })
            .unwrap_or_else(|| Rect::new(0.0, 0.0, 1000.0, 700.0))
    }

    pub fn focus_direction(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_primary_view.is_some() {
            return;
        }
        self.maximized_pane = None;
        let bounds = self.current_canvas_rect();
        let gutter = f32::from(cx.global::<AppThemeState>().theme.pane_gutter);
        if self
            .model
            .focus_pane_direction(direction, bounds, gutter)
            .is_some()
        {
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn swap_pane_direction(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_primary_view.is_some() {
            return;
        }
        self.maximized_pane = None;
        let bounds = self.current_canvas_rect();
        let gutter = f32::from(cx.global::<AppThemeState>().theme.pane_gutter);
        if self
            .model
            .swap_focused_pane_direction(direction, bounds, gutter)
        {
            self.focus_active_terminal(window, cx);
            self.schedule_persist(cx);
        }
    }

    pub fn reset_split_ratio(&mut self, split_id: SplitId, cx: &mut Context<Self>) {
        if self.model.reset_split_ratio(split_id) {
            self.schedule_persist(cx);
            cx.notify();
        }
    }

    pub fn toggle_find_in_focused_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open() {
            self.overlay = OverlayKind::None;
        }
        if let Some(pane_id) = self.model.focused_pane_id()
            && let Some(surface) = self.pane_surfaces.get(&pane_id).cloned()
        {
            match surface {
                PaneSurface::Terminal(view) => {
                    view.update(cx, |terminal_view, cx| {
                        if terminal_view.find_open {
                            terminal_view.close_find(window, cx);
                        } else {
                            terminal_view.open_find(window, cx);
                        }
                    });
                }
                PaneSurface::CodeEditor(view) => {
                    view.update(cx, |editor_view, cx| {
                        editor_view.toggle_or_focus_find(window, cx);
                    });
                }
                PaneSurface::Agent(view) => {
                    view.update(cx, |agent_view, cx| {
                        agent_view.open_find_bar(window, cx);
                    });
                }
                _ => {}
            }
        }
    }

    pub fn begin_rename_tab(
        &mut self,
        tab_id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .model
            .spaces
            .iter()
            .flat_map(|space| space.tabs.iter())
            .find(|tab| tab.id == tab_id)
            .map(|tab| self.tab_display_title(tab, cx).to_string())
            .unwrap_or_default();
        self.renaming_tab = Some(tab_id);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(current, cx);
            input.select_all_text(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_filter_open = false;
        self.filter_input.update(cx, |input, cx| input.clear(cx));
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn open_new_space_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_space_modal_with_worktree(false, window, cx);
    }

    pub fn open_new_space_modal_with_worktree(
        &mut self,
        create_worktree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::macos_webview::focus_parent_window_view(window);
        let default_dir = self.model.focused_pane_cwd().display().to_string();
        self.renaming_tab = None;
        self.overlay = OverlayKind::NewSpace {
            create_worktree,
            connect_ssh: false,
            error: None,
        };
        self.new_space_name_input.update(cx, |input, cx| {
            input.set_value("", cx);
            if !create_worktree {
                input.focus(window, cx);
            }
        });
        self.new_space_dir_input
            .update(cx, |input, cx| input.set_value(default_dir, cx));
        self.new_space_branch_input.update(cx, |input, cx| {
            input.set_value("", cx);
            if create_worktree {
                input.focus(window, cx);
            }
        });
        self.new_space_ssh_host_input
            .update(cx, |input, cx| input.set_value("", cx));
        cx.notify();
    }

    pub fn toggle_new_space_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let OverlayKind::NewSpace {
            create_worktree,
            connect_ssh,
            error,
        } = &mut self.overlay
        {
            *create_worktree = !*create_worktree;
            if *create_worktree {
                *connect_ssh = false;
            }
            *error = None;
            let now_enabled = *create_worktree;
            if now_enabled {
                self.new_space_branch_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
        }
    }

    pub fn toggle_new_space_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let OverlayKind::NewSpace {
            create_worktree,
            connect_ssh,
            error,
        } = &mut self.overlay
        {
            *connect_ssh = !*connect_ssh;
            if *connect_ssh {
                *create_worktree = false;
            }
            *error = None;
            let now_enabled = *connect_ssh;
            if now_enabled {
                self.new_space_dir_input
                    .update(cx, |input, cx| input.set_value("", cx));
                self.new_space_ssh_host_input
                    .update(cx, |input, cx| input.focus(window, cx));
            } else {
                let default_dir = self.model.focused_pane_cwd().display().to_string();
                self.new_space_dir_input
                    .update(cx, |input, cx| input.set_value(default_dir, cx));
            }
            cx.notify();
        }
    }

    pub fn submit_new_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (create_worktree, connect_ssh) = match self.overlay {
            OverlayKind::NewSpace {
                create_worktree,
                connect_ssh,
                ..
            } => (create_worktree, connect_ssh),
            _ => return,
        };
        let raw_name = self.new_space_name_input.read(cx).value().to_string();
        let raw_dir = self.new_space_dir_input.read(cx).value().to_string();
        let raw_branch = self.new_space_branch_input.read(cx).value().to_string();
        let raw_ssh_host = self.new_space_ssh_host_input.read(cx).value().to_string();

        if connect_ssh {
            let ssh_cmd = match build_ssh_remote_command(&raw_ssh_host, &raw_dir) {
                Ok(cmd) => cmd,
                Err(err) => {
                    self.overlay = OverlayKind::NewSpace {
                        create_worktree: false,
                        connect_ssh: true,
                        error: Some(format!("SSH configuration error: {err}")),
                    };
                    cx.notify();
                    return;
                }
            };
            let host_label = raw_ssh_host.trim();
            let name = if raw_name.trim().is_empty() {
                format!("ssh:{host_label}")
            } else {
                raw_name.trim().to_string()
            };
            let local_cwd = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
            let (_, _, pane_id) = self.model.create_space(name, local_cwd, None);
            if let Some(PaneDescriptor::Terminal { command, .. }) =
                self.model.panes.get_mut(&pane_id)
            {
                *command = Some(ssh_cmd);
            }
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.confirming_delete_space = None;
            self.overlay = OverlayKind::None;
            self.ensure_pane_spawned(pane_id, window, cx);
            self.focus_active_terminal(window, cx);
            self.refresh_titlebar_diff_stats(cx);
            self.schedule_persist(cx);
            return;
        }

        let expanded = expand_tilde(&raw_dir);
        if !expanded.is_dir() {
            self.overlay = OverlayKind::NewSpace {
                create_worktree,
                connect_ssh: false,
                error: Some(format!("Directory does not exist: {}", expanded.display())),
            };
            cx.notify();
            return;
        }

        let target_dir = if create_worktree {
            let branch = raw_branch.trim();
            if branch.is_empty() {
                self.overlay = OverlayKind::NewSpace {
                    create_worktree: true,
                    connect_ssh: false,
                    error: Some("Enter a Git branch name for the new worktree.".to_string()),
                };
                cx.notify();
                return;
            }
            let sanitized_branch: String = branch
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                        ch
                    } else {
                        '-'
                    }
                })
                .collect();
            let repo_name = expanded
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("repo");
            let parent = expanded
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| expanded.clone());
            let wt_path = parent.join(format!("{repo_name}-{sanitized_branch}"));

            match create_git_worktree(&expanded, branch, &wt_path) {
                Ok(created_path) => created_path,
                Err(err) => {
                    self.overlay = OverlayKind::NewSpace {
                        create_worktree: true,
                        connect_ssh: false,
                        error: Some(format!("Worktree failed: {err}")),
                    };
                    cx.notify();
                    return;
                }
            }
        } else {
            expanded
        };

        let name = if raw_name.trim().is_empty() {
            if create_worktree && !raw_branch.trim().is_empty() {
                raw_branch.trim().to_string()
            } else {
                target_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Space")
                    .to_string()
            }
        } else {
            raw_name.trim().to_string()
        };

        let (_, _, pane_id) = self.model.create_space(name, target_dir, None);
        self.active_primary_view = None;
        self.maximized_pane = None;
        self.confirming_delete_space = None;
        self.overlay = OverlayKind::None;
        self.ensure_pane_spawned(pane_id, window, cx);
        self.focus_active_terminal(window, cx);
        self.refresh_titlebar_diff_stats(cx);
        self.schedule_persist(cx);
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::macos_webview::focus_parent_window_view(window);
        self.renaming_tab = None;
        self.confirming_delete_space = None;
        self.overlay = OverlayKind::CommandPalette { selected_idx: 0 };
        self.palette_scroll_handle.scroll_to_item(0);
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", cx);
            input.focus(window, cx);
        });
        self.refresh_palette_files(cx);
        cx.notify();
    }

    fn refresh_palette_files(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.model.active_space().map(|s| s.root_dir.clone()) else {
            self.palette_project_files.clear();
            self._palette_files_task = None;
            return;
        };
        self._palette_files_task = Some(cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { index_project_files(&root, 800) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.palette_project_files = files;
                cx.notify();
            });
        }));
    }

    pub fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, OverlayKind::CommandPalette { .. }) {
            self.close_overlay(window, cx);
        } else {
            self.open_command_palette(window, cx);
        }
    }

    fn move_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).value().to_string();
        let count = build_palette_entries(self, &query, cx).len();
        if count == 0 {
            return;
        }
        if let OverlayKind::CommandPalette { selected_idx } = &mut self.overlay {
            let max_idx = count - 1;
            let next = if delta < 0 {
                selected_idx.saturating_sub(delta.unsigned_abs())
            } else {
                selected_idx.saturating_add(delta as usize).min(max_idx)
            };
            *selected_idx = next;
            self.palette_scroll_handle.scroll_to_item(next);
            cx.notify();
        }
    }

    fn confirm_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected_idx = match self.overlay {
            OverlayKind::CommandPalette { selected_idx } => selected_idx,
            _ => return,
        };
        let query = self.palette_input.read(cx).value().to_string();
        let entries = build_palette_entries(self, &query, cx);
        if entries.is_empty() {
            self.close_overlay(window, cx);
            return;
        }
        let clamped = selected_idx.min(entries.len() - 1);
        let action = entries[clamped].action.clone();
        self.execute_palette_action(action, window, cx);
    }

    pub fn sync_settings_inputs_from_app(&mut self, cx: &mut Context<Self>) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let shell_str = settings.default_shell.unwrap_or_default();
        let semantic_str = settings.semantic_escape_chars;
        let prompt_glyph_str = settings.prompt.custom_prompt_glyph;
        let seed_str = settings.m3_seed_hex.unwrap_or_default();
        let omp_bin_str = settings.agent_config.custom_omp_binary.unwrap_or_default();
        let agent_flags_str = settings.agent_config.extra_cli_flags;
        let pi_bin_str = settings.agent_config.custom_pi_binary.unwrap_or_default();

        self.settings_shell_input
            .update(cx, |input, cx| input.set_value(shell_str, cx));
        self.settings_semantic_chars_input
            .update(cx, |input, cx| input.set_value(semantic_str, cx));
        self.settings_prompt_glyph_input
            .update(cx, |input, cx| input.set_value(prompt_glyph_str, cx));
        self.settings_m3_seed_input
            .update(cx, |input, cx| input.set_value(seed_str, cx));
        self.settings_omp_binary_input
            .update(cx, |input, cx| input.set_value(omp_bin_str, cx));
        self.settings_agent_flags_input
            .update(cx, |input, cx| input.set_value(agent_flags_str, cx));
        self.settings_pi_binary_input
            .update(cx, |input, cx| input.set_value(pi_bin_str, cx));
    }

    pub(crate) fn active_app_surface(&self) -> Option<&PaneSurface> {
        match &self.active_primary_view {
            Some(kind) => self.primary_view_surfaces.get(&(self.model.active_space_id, kind.clone())),
            None => self.pane_surfaces.get(&self.model.focused_pane_id()?),
        }
    }

    pub(crate) fn active_app_settings(&self) -> Option<SettingsCategory> {
        Some(match self.active_app_surface()? {
            PaneSurface::Terminal(_) => SettingsCategory::TerminalAndInput,
            PaneSurface::Agent(_) => SettingsCategory::Agents,
            PaneSurface::Diff(_) => SettingsCategory::Diff,
            PaneSurface::FileExplorer(_) | PaneSurface::CodeEditor(_) => SettingsCategory::Files,
            PaneSurface::Kanban(_) => SettingsCategory::Kanban,
            PaneSurface::DesignStudio(_) => SettingsCategory::DesignStudio,
            PaneSurface::Whiteboard(_) => SettingsCategory::Whiteboard,
            PaneSurface::MarkdownEditor(_) => SettingsCategory::Notes,
            PaneSurface::Browser(_) => SettingsCategory::Browser,
            PaneSurface::SourceControl(_) => SettingsCategory::SourceControl,
            PaneSurface::Inbox(_) => SettingsCategory::Inbox,
            PaneSurface::Automations(_) => SettingsCategory::Automations,
            _ => return None,
        })
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, OverlayKind::Settings) {
            self.close_overlay(window, cx);
        } else {
            crate::macos_webview::focus_parent_window_view(window);
            self.renaming_tab = None;
            reset_pi_settings_transient_ui(0);
            self.settings_reset_confirm = false;
            self.settings_agent_reset_confirm = false;
            self.sync_settings_inputs_from_app(cx);
            self.settings_search_input.update(cx, |input, cx| {
                input.set_value("", cx);
            });
            self.overlay = OverlayKind::Settings;
            self.settings_sidebar_scroll_handle
                .scroll_to_item(self.settings_category.sidebar_scroll_index());
            window.focus(&self.settings_focus_handle, cx);
            self.refresh_agent_configs(cx);
            self.refresh_pi_resources(cx);
            self.refresh_mcp_and_skills(cx);
            self.refresh_diagnostics(cx);
            cx.notify();
        }
    }

    pub fn refresh_shell_status(&mut self, cx: &mut Context<Self>) {
        let configured_shell = cx.global::<AppThemeState>().settings.default_shell.clone();
        let probe_task = cx.background_spawn(async move {
            const CANDIDATE_SHELLS: &[&str] = &[
                "/bin/zsh",
                "/bin/bash",
                "/opt/homebrew/bin/fish",
                "/opt/homebrew/bin/nu",
                "/usr/local/bin/fish",
            ];
            let detected: Vec<String> = CANDIDATE_SHELLS
                .iter()
                .filter(|path| std::path::Path::new(path).exists())
                .map(|path| (*path).to_string())
                .collect();
            let valid = match configured_shell.as_deref() {
                None => true,
                Some(path) => std::path::Path::new(path).is_file(),
            };
            (detected, valid)
        });
        self._settings_shells_task = Some(cx.spawn(async move |this, cx| {
            let (detected, valid) = probe_task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.detected_shells = detected;
                workspace.default_shell_valid = valid;
                cx.notify();
            });
        }));
    }

    pub fn apply_m3_seed_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.settings_m3_seed_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            self.mutate_settings(|s| s.m3_seed_hex = None, cx);
            return;
        }
        if let Some(rgb) = m3_color::dynamic::SeedScheme::parse_hex(&raw) {
            let normalized = format!("#{rgb:06X}");
            self.mutate_settings(
                |s| {
                    s.m3_seed_hex = Some(normalized.clone());
                    s.accent_preset = term_core::AccentPreset::ThemeDefault;
                },
                cx,
            );
            self.settings_m3_seed_input
                .update(cx, |input, cx| input.set_value(normalized, cx));
        }
    }

    pub fn refresh_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.settings_diagnostics_loading = true;
        self.refresh_shell_status(cx);
        self._settings_diagnostics_task = Some(cx.spawn(async move |this, cx| {
            let diag = cx
                .background_executor()
                .spawn(async move { collect_workspace_diagnostics() })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.settings_diagnostics = Some(diag);
                workspace.settings_diagnostics_loading = false;
                cx.notify();
            });
        }));
    }

    pub fn refresh_agent_configs(&mut self, cx: &mut Context<Self>) {
        let cwd = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        self.settings_agent_configs_loading = true;
        let scan_task = cx.background_spawn(async move { discover_agent_configs(&cwd) });
        self._agent_configs_task = Some(cx.spawn(async move |this, cx| {
            let discovered = scan_task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.discovered_agent_configs = discovered;
                workspace.settings_agent_configs_loading = false;
                cx.notify();
            });
        }));
    }

    pub fn refresh_pi_resources(&mut self, cx: &mut Context<Self>) {
        let cwd = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        self.settings_pi_resources_loading = true;
        self._pi_resources_task = Some(cx.spawn(async move |this, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move { discover_pi_resources(&cwd) })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.discovered_pi_resources = discovered;
                workspace.settings_pi_resources_loading = false;
                cx.notify();
            });
        }));
    }

    pub fn sync_pi_settings_now(&mut self, cx: &mut Context<Self>) {
        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        self.pi_sync_status = Some("Syncing Emu config…".to_string());
        cx.notify();
        self._pi_sync_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    term_core::sync_runtime_settings_to_disk_with_config(&agent_cfg.pi, &agent_cfg)
                        .map(|path| format!("Synced {}", compact_home_path(&path)))
                        .map_err(|err| format!("Config sync failed: {err}"))
                })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.pi_sync_status = Some(match outcome {
                    Ok(msg) => msg,
                    Err(err) => err,
                });
                workspace.refresh_pi_resources(cx);
                workspace.refresh_agent_configs(cx);
                cx.notify();
            });
        }));
    }

    pub fn import_pi_settings_now(&mut self, cx: &mut Context<Self>) {
        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        self.pi_sync_status = Some("Importing Emu config…".to_string());
        cx.notify();
        self._pi_sync_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let is_omp = term_core::resolve_agent_binary_with_config(
                        AgentBackend::Emu,
                        &agent_cfg,
                    )
                    .is_some_and(|p| term_core::is_omp_binary(&p));
                    let omp_path = global_omp_config_path().filter(|p| p.is_file());
                    let pi_path = global_pi_settings_path().filter(|p| p.is_file());
                    let source_path = if is_omp {
                        omp_path.or(pi_path)
                    } else {
                        pi_path
                    };
                    let Some(source_path) = source_path else {
                        return Err(if is_omp {
                            "No readable ~/.omp/agent/config.yml or ~/.pi/agent/settings.json found"
                                .to_string()
                        } else {
                            "No readable ~/.pi/agent/settings.json found".to_string()
                        });
                    };
                    let imported = term_core::load_runtime_settings_from_disk_with_config(
                        &agent_cfg.pi,
                        &agent_cfg,
                    );
                    Ok((imported, source_path))
                })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                match outcome {
                    Ok((mut imported, source_path)) => {
                        let preserve_sync = cx
                            .global::<AppThemeState>()
                            .settings
                            .agent_config
                            .pi
                            .sync_to_pi_json;
                        imported.sync_to_pi_json = preserve_sync;
                        let imported_model = imported.default_model.clone();
                        let imported_effort =
                            agent_effort_for_thinking_level(imported.default_thinking_level);
                        cx.global_mut::<AppThemeState>().update(|s| {
                            s.agent_config.pi = imported.clone();
                            if !imported_model.is_empty() {
                                s.agent_config.default_model = imported_model.clone();
                            }
                            s.agent_config.default_effort = imported_effort;
                            s.agent_surface
                                .apply_from_pi_appearance(&s.agent_config.pi.appearance);
                            if s.agent_config.pi.hide_thinking_block {
                                s.agent_surface.thinking_style =
                                    term_core::AgentThinkingStyle::Hidden;
                                s.agent_config.thinking_visibility =
                                    term_core::ThinkingVisibility::Hidden;
                            } else if s.agent_config.pi.model.expand_thinking_blocks {
                                s.agent_surface.thinking_style =
                                    term_core::AgentThinkingStyle::Expanded;
                                s.agent_config.thinking_visibility =
                                    term_core::ThinkingVisibility::Expanded;
                            }
                            s.agent_surface.omit_thinking_summaries =
                                s.agent_config.pi.model.omit_thinking_summaries;
                            let _ = term_core::write_emu_settings_overlay(&s.agent_config.pi);
                        });
                        let next_agent_config =
                            cx.global::<AppThemeState>().settings.agent_config.clone();
                        let whiteboard_views: Vec<Entity<WhiteboardView>> = workspace
                            .pane_surfaces
                            .values()
                            .chain(workspace.primary_view_surfaces.values())
                            .filter_map(|surface| match surface {
                                PaneSurface::Whiteboard(view) => Some(view.clone()),
                                _ => None,
                            })
                            .collect();
                        for view in whiteboard_views {
                            let cfg = next_agent_config.clone();
                            view.update(cx, |wb, cx| wb.set_agent_config(cfg, cx));
                        }
                        workspace.sync_settings_inputs_from_app(cx);
                        workspace.schedule_persist(cx);
                        workspace.pi_sync_status =
                            Some(format!("Imported {}", compact_home_path(&source_path)));
                        workspace.refresh_pi_resources(cx);
                        workspace.refresh_agent_configs(cx);
                    }
                    Err(err) => {
                        workspace.pi_sync_status = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn render_emu_sections(
        &self,
        category: PiSettingsCategory,
        query: &str,
        cx: &Context<Self>,
    ) -> (Vec<AnyElement>, usize) {
        let settings = &cx.global::<AppThemeState>().settings;
        let space = self.model.active_space();
        let cwd = space.map(|s| compact_home_path(&s.root_dir)).unwrap_or_default();
        let branch = space.and_then(|s| s.git.as_ref()?.branch.as_deref());
        let weak_mut = cx.entity().downgrade();
        let weak_open = cx.entity().downgrade();
        let weak_prov = cx.entity().downgrade();
        let weak_ui = cx.entity().downgrade();
        render_pi_settings_sections(
            0,
            category,
            query,
            settings,
            &settings.agent_config.pi,
            &self.discovered_pi_resources,
            &cwd,
            branch,
            BezelTheme::of(cx),
            move |mutate, _window, cx| {
                let _ = weak_mut.update(cx, |this, cx| {
                    this.mutate_workspace_pi_settings(mutate, cx);
                });
            },
            move |path, window, cx| {
                let _ = weak_open.update(cx, |this, cx| {
                    this.close_overlay(window, cx);
                    this.open_file_in_code_editor(path, None, window, cx);
                });
            },
            move |action, window, cx| {
                let _ = weak_prov.update(cx, |this, cx| match action {
                    PiProviderModalAction::LaunchProviderLogin {
                        label, command, ..
                    } => {
                        this.close_overlay(window, cx);
                        this.run_quick_task_in_terminal(
                            QuickTask {
                                id: format!("provider-login-{}", now_unix_ms()),
                                label,
                                command,
                                source: "emu".to_string(),
                            },
                            window,
                            cx,
                        );
                    }
                    PiProviderModalAction::RefreshModels => {
                        for surface in this.pane_surfaces.values().chain(this.primary_view_surfaces.values()) {
                            if let PaneSurface::Agent(view) = surface {
                                view.update(cx, |v, cx| v.refresh_available_models(cx));
                            }
                        }
                        cx.notify();
                    }
                });
            },
            move |window, cx| {
                let _ = weak_ui.update(cx, |_, cx| cx.notify());
                window.refresh();
            },
        )
    }

    fn mutate_workspace_pi_settings(
        &mut self,
        mutate: Box<dyn FnOnce(&mut PiSettings)>,
        cx: &mut Context<Self>,
    ) {
        let prev_pi = cx.global::<AppThemeState>().settings.agent_config.pi.clone();
        self.mutate_settings(
            |s| {
                mutate(&mut s.agent_config.pi);
                if s.agent_config.pi.default_model != prev_pi.default_model {
                    s.agent_config.default_model = s.agent_config.pi.default_model.clone();
                }
                if s.agent_config.pi.default_thinking_level != prev_pi.default_thinking_level {
                    s.agent_config.default_effort =
                        agent_effort_for_thinking_level(s.agent_config.pi.default_thinking_level);
                }
                s.agent_config.sanitize();
                if s.agent_config.pi.appearance != prev_pi.appearance {
                    s.agent_surface
                        .apply_from_pi_appearance(&s.agent_config.pi.appearance);
                }
                if s.agent_config.pi.hide_thinking_block != prev_pi.hide_thinking_block
                    || s.agent_config.pi.model.expand_thinking_blocks
                        != prev_pi.model.expand_thinking_blocks
                {
                    if s.agent_config.pi.hide_thinking_block {
                        s.agent_surface.thinking_style = term_core::AgentThinkingStyle::Hidden;
                        s.agent_config.thinking_visibility = term_core::ThinkingVisibility::Hidden;
                    } else if s.agent_config.pi.model.expand_thinking_blocks {
                        s.agent_surface.thinking_style = term_core::AgentThinkingStyle::Expanded;
                        s.agent_config.thinking_visibility =
                            term_core::ThinkingVisibility::Expanded;
                    } else {
                        s.agent_surface.thinking_style =
                            term_core::AgentThinkingStyle::TernNarrative;
                        s.agent_config.thinking_visibility =
                            term_core::ThinkingVisibility::Collapsed;
                    }
                }
                if s.agent_config.pi.model.omit_thinking_summaries
                    != prev_pi.model.omit_thinking_summaries
                {
                    s.agent_surface.omit_thinking_summaries =
                        s.agent_config.pi.model.omit_thinking_summaries;
                }
                if s.agent_config.pi.model.system_prompt_override
                    != prev_pi.model.system_prompt_override
                    || s.agent_config.pi.model.tool_prompt_overrides
                        != prev_pi.model.tool_prompt_overrides
                {
                    let _ = term_core::write_emu_prompts_overlay(&s.agent_config.pi.model);
                }
            },
            cx,
        );
        let next_pi = cx.global::<AppThemeState>().settings.agent_config.pi.clone();
        let next_surface = cx.global::<AppThemeState>().settings.agent_surface.clone();
        for surface in self
            .pane_surfaces
            .values()
            .chain(self.primary_view_surfaces.values())
        {
            if let PaneSurface::Agent(view) = surface {
                view.update(cx, |v, cx| {
                    v.apply_external_pi_settings_sync(&prev_pi, &next_pi, &next_surface, cx);
                });
            }
        }
    }

    pub fn settings_reset_category(
        &mut self,
        category: SettingsCategory,
        cx: &mut Context<Self>,
    ) {
        self.settings_agent_reset_confirm = false;
        self.settings_reset_confirm = false;
        match category {
            SettingsCategory::Kanban => {
                let id = self.model.active_space_id;
                self.mutate_settings(|s| { s.kanban_views.remove(&id); }, cx);
            }
            SettingsCategory::Files => {
                if let Some(root) = self.model.active_space().map(|s| s.root_dir.clone()) {
                    self.set_hidden_files(&root, false, cx);
                }
            }
            SettingsCategory::Diff => self.mutate_settings(|s| s.diff_file_rail = None, cx),
            SettingsCategory::Browser => self.mutate_settings(|s| s.browser_bookmarks_bar = None, cx),
            SettingsCategory::SourceControl => self.mutate_settings(|s| s.scm_collapse_untracked = AppSettings::default().scm_collapse_untracked, cx),
            SettingsCategory::Notes => self.mutate_settings(|s| s.notes_wide = AppSettings::default().notes_wide, cx),
            SettingsCategory::DesignStudio => self.mutate_settings(|s| s.design_manual_preview = AppSettings::default().design_manual_preview, cx),
            SettingsCategory::Whiteboard => self.mutate_settings(|s| s.whiteboard_tool_lock = AppSettings::default().whiteboard_tool_lock, cx),
            SettingsCategory::Inbox => {
                self.mutate_settings(
                    |s| s.inbox_start_unread = AppSettings::default().inbox_start_unread,
                    cx,
                );
            }
            SettingsCategory::Automations => {
                self.mutate_settings(
                    |s| s.automation_notify_on_launch = AppSettings::default().automation_notify_on_launch,
                    cx,
                );
            }
            SettingsCategory::Agents => {
                self.mutate_settings(
                    |s| {
                        s.agent_config = AgentHarnessSettings::default();
                        s.agent_surface = term_core::AgentSurfaceConfig::default();
                        s.agent_surface
                            .sync_to_pi_appearance(&mut s.agent_config.pi.appearance);
                    },
                    cx,
                );
                self.sync_settings_inputs_from_app(cx);
            }
            SettingsCategory::TerminalAndInput => {
                self.mutate_settings(
                    |s| {
                        let defaults = AppSettings::default();
                        s.scrollback_lines = defaults.scrollback_lines;
                        s.scroll_multiplier = defaults.scroll_multiplier;
                        s.smooth_scrolling = defaults.smooth_scrolling;
                        s.elastic_overscroll = defaults.elastic_overscroll;
                        s.scrollbar_visibility = defaults.scrollbar_visibility;
                        s.three_finger_swipes = defaults.three_finger_swipes;
                        s.scroll_speed_percent = defaults.scroll_speed_percent;
                        s.option_as_meta = defaults.option_as_meta;
                        s.confirm_multiline_paste = defaults.confirm_multiline_paste;
                        s.copy_on_select = defaults.copy_on_select;
                        s.trim_trailing_whitespace = defaults.trim_trailing_whitespace;
                        s.scroll_to_bottom_on_input = defaults.scroll_to_bottom_on_input;
                        s.semantic_escape_chars = defaults.semantic_escape_chars;
                        s.native_program_surfaces = defaults.native_program_surfaces;
                        s.native_command_output = defaults.native_command_output;
                        s.fold_output_longer_than = defaults.fold_output_longer_than;
                        s.native_completion = defaults.native_completion;
                        s.native_composer_editing = defaults.native_composer_editing;
                        s.terminal_ide_composer_enabled = defaults.terminal_ide_composer_enabled;
                        s.autocorrect_in_chat = defaults.autocorrect_in_chat;
                        s.prompt = TerminalPromptSettings::default();
                    },
                    cx,
                );
                self.sync_settings_inputs_from_app(cx);
            }
            _ => {}
        }
    }

    pub fn refresh_mcp_and_skills(&mut self, cx: &mut Context<Self>) {
        let root = self.model.active_space().map(|s| s.root_dir.clone());
        self.settings_mcp_loading = true;
        self._settings_mcp_task = Some(cx.spawn(async move |this, cx| {
            let (servers, skills) = cx
                .background_executor()
                .spawn(async move {
                    let servers = discover_mcp_servers(root.as_deref());
                    let skills = discover_skills(root.as_deref());
                    (servers, skills)
                })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.settings_mcp_servers = servers;
                workspace.settings_skills = skills;
                workspace.settings_mcp_loading = false;
                cx.notify();
            });
        }));
    }

    pub fn select_settings_category(
        &mut self,
        category: SettingsCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        reset_pi_settings_transient_ui(0);
        self.settings_category = category;
        self.settings_sidebar_scroll_handle
            .scroll_to_item(category.sidebar_scroll_index());
        self.settings_reset_confirm = false;
        self.settings_agent_reset_confirm = false;
        self.settings_search_input
            .update(cx, |input, cx| input.clear(cx));
        self.settings_scroll_handle.scroll_to_item(0);
        window.focus(&self.settings_focus_handle, cx);
        if matches!(category, SettingsCategory::Agents) {
            self.refresh_agent_configs(cx);
            self.refresh_pi_resources(cx);
        } else if matches!(category, SettingsCategory::McpAndSkills) {
            self.refresh_mcp_and_skills(cx);
        } else if matches!(category, SettingsCategory::ShellAndBehavior) {
            self.refresh_diagnostics(cx);
        }
        cx.notify();
    }

    pub fn handle_reset_defaults_click(&mut self, cx: &mut Context<Self>) {
        self.settings_agent_reset_confirm = false;
        if !self.settings_reset_confirm {
            self.settings_reset_confirm = true;
            cx.notify();
            return;
        }
        self.settings_reset_confirm = false;
        let prev_pi = cx
            .global::<AppThemeState>()
            .settings
            .agent_config
            .pi
            .clone();
        let prev_runtime =
            TerminalRuntimeOptions::from_settings(&cx.global::<AppThemeState>().settings);
        cx.global_mut::<AppThemeState>().reset_defaults();
        let next_settings = cx.global::<AppThemeState>().settings.clone();
        crate::theme::sync_bezel_theme(&next_settings, cx);
        cx.refresh_windows();
        let next_runtime = TerminalRuntimeOptions::from_settings(&next_settings);
        if prev_runtime != next_runtime {
            for session in self.pane_sessions.values() {
                session.read(cx).engine.apply_options(next_runtime.clone());
            }
        }
        self.sync_settings_inputs_from_app(cx);
        self.default_shell_valid = true;
        self.refresh_shell_status(cx);
        if next_settings.agent_config.pi.sync_to_pi_json
            && next_settings.agent_config.pi != prev_pi
        {
            self.sync_pi_settings_now(cx);
        }
        self.schedule_persist(cx);
        cx.notify();
    }

    pub fn open_session_config_file(&mut self, cx: &mut Context<Self>) {
        self.persist_sync(cx);
        if let Some(path) = self.session_path.clone() {
            cx.background_spawn(async move {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open").arg(&path).spawn();
                }
            })
            .detach();
        }
    }

    pub fn open_settings_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        let Some(path) = self.session_path.clone().or_else(default_session_path) else {
            return;
        };
        if self.session_path.as_ref() == Some(&path) {
            self.persist_sync(cx);
        } else if !path.exists() {
            let settings = cx.global::<AppThemeState>().settings.clone();
            let session = PersistedSession::new(self.model.clone(), settings);
            let _guard = self.persist_write_lock.lock();
            if let Err(err) = save_session(&path, &session) {
                tracing::warn!(
                    "Failed to initialize settings file {}: {}",
                    path.display(),
                    err
                );
            }
        }
        self.open_file_in_code_editor(path, None, window, cx);
    }

    pub fn toggle_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, OverlayKind::Notifications) {
            self.close_overlay(window, cx);
        } else {
            crate::macos_webview::focus_parent_window_view(window);
            self.renaming_tab = None;
            self.overlay = OverlayKind::Notifications;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, OverlayKind::Settings) {
            reset_pi_settings_transient_ui(0);
        }
        self.overlay = OverlayKind::None;
        self.settings_reset_confirm = false;
        self.settings_agent_reset_confirm = false;
        self.focus_active_terminal(window, cx);
    }

    pub fn toggle_dev_hud(&mut self, cx: &mut Context<Self>) {
        self.dev_hud_open = !self.dev_hud_open;
        if self.dev_hud_open {
            self.dev_hud.reset_frame_timer();
            self.dev_hud.record_action("ToggleDevHud");
        }
        cx.notify();
    }

    pub fn toggle_terminal_ide_composer(&mut self, cx: &mut Context<Self>) {
        self.mutate_settings(
            |s| s.terminal_ide_composer_enabled = !s.terminal_ide_composer_enabled,
            cx,
        );
        if self.dev_hud_open {
            self.dev_hud.record_action("ToggleTerminalIdeComposer");
        }
    }

    pub fn open_layouts_modal(
        &mut self,
        initial_tab: LayoutsModalTab,
        focus_save_input: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::macos_webview::focus_parent_window_view(window);
        self.renaming_tab = None;
        self.layouts_status = None;
        self.tmux_error = None;
        self.overlay = OverlayKind::LayoutsModal {
            active_tab: initial_tab,
        };
        if focus_save_input {
            let input_focus = self.layouts_name_input.focus_handle(cx);
            window.focus(&input_focus, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        self.refresh_layouts_modal_data(cx);
        if self.dev_hud_open {
            self.dev_hud.record_action("OpenLayoutsModal");
        }
        cx.notify();
    }

    pub fn set_layouts_modal_tab(&mut self, tab: LayoutsModalTab, cx: &mut Context<Self>) {
        if let OverlayKind::LayoutsModal { active_tab } = &mut self.overlay {
            *active_tab = tab;
            cx.notify();
        }
    }

    pub fn refresh_layouts_modal_data(&mut self, cx: &mut Context<Self>) {
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        self.layouts_loading = true;
        self.quick_tasks_loading = true;
        self.tmux_loading = true;
        self.tmux_error = None;
        self._layouts_refresh_task = Some(cx.spawn(async move |this, cx| {
            let (layouts, tasks, tmux_avail, tmux_result) = cx
                .background_executor()
                .spawn(async move {
                    let layouts = load_saved_layouts(&root_dir);
                    let tasks = discover_quick_tasks(&root_dir);
                    let (avail, sessions) = probe_tmux_sessions();
                    (layouts, tasks, avail, sessions)
                })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.layouts_list = layouts;
                ws.layouts_loading = false;
                ws.quick_tasks = tasks;
                ws.quick_tasks_loading = false;
                ws.tmux_available = Some(tmux_avail);
                ws.tmux_loading = false;
                match tmux_result {
                    Ok(sessions) => {
                        ws.tmux_sessions = sessions;
                        ws.tmux_error = None;
                    }
                    Err(err) => {
                        ws.tmux_sessions.clear();
                        ws.tmux_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn save_current_tab_as_layout(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_tab) = self.model.active_tab() else {
            self.layouts_status = Some("No active tab to capture.".to_string());
            cx.notify();
            return;
        };
        let raw_name = self.layouts_name_input.read(cx).value().trim().to_string();
        let layout_name = if raw_name.is_empty() {
            let fallback = self.tab_display_title(active_tab, cx).to_string();
            if fallback.trim().is_empty() {
                "Custom Layout".to_string()
            } else {
                fallback
            }
        } else {
            raw_name
        };

        let captured = capture_layout_from_split_tree(&layout_name, &active_tab.root, &self.model.panes);
        let saved_name = captured.name.clone();
        self.layouts_list.push(captured);
        self.layouts_name_input
            .update(cx, |input, cx| input.clear(cx));
        self.layouts_status = Some(format!("Saved layout \"{saved_name}\""));

        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let snapshot = self.layouts_list.clone();
        self._layouts_save_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { save_custom_layouts(&root_dir, &snapshot) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |ws, cx| {
                    ws.layouts_status = Some(format!("Failed to save layouts: {err}"));
                    cx.notify();
                });
            }
        }));
        if self.dev_hud_open {
            self.dev_hud.record_action("SaveCurrentLayout");
        }
        cx.notify();
    }

    pub fn delete_custom_layout(&mut self, layout_id: String, cx: &mut Context<Self>) {
        let before = self.layouts_list.len();
        self.layouts_list
            .retain(|layout| layout.builtin || layout.id != layout_id);
        if self.layouts_list.len() == before {
            return;
        }
        self.layouts_status = Some("Removed custom layout.".to_string());
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let snapshot = self.layouts_list.clone();
        self._layouts_save_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { save_custom_layouts(&root_dir, &snapshot) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |ws, cx| {
                    ws.layouts_status = Some(format!("Failed to save layouts: {err}"));
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    pub fn apply_saved_layout(
        &mut self,
        layout: SavedWorkspaceLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let space_id = self.model.active_space_id;
        let root_dir = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let agent_cfg = cx.global::<AppThemeState>().settings.agent_config.clone();
        let default_backend = resolve_default_backend(&agent_cfg);

        let mut created_panes: Vec<(PaneId, PaneDescriptor)> = Vec::new();
        let split_root = instantiate_layout_node(
            &layout.root,
            &root_dir,
            default_backend,
            &agent_cfg,
            &mut created_panes,
        );
        let Some(&(first_pane_id, _)) = created_panes.first() else {
            return;
        };

        for (pane_id, desc) in &created_panes {
            self.model.panes.insert(*pane_id, desc.clone());
        }

        let new_tab = Tab {
            id: TabId::new(),
            custom_title: Some(layout.name.clone()),
            root: split_root,
            focused_pane_id: first_pane_id,
        };
        let new_tab_id = new_tab.id;

        if let Some(space) = self.model.spaces.iter_mut().find(|s| s.id == space_id) {
            space.tabs.push(new_tab);
            space.active_tab_id = Some(new_tab_id);
        } else {
            for (pane_id, _) in &created_panes {
                self.model.panes.remove(pane_id);
            }
            return;
        }

        self.active_primary_view = None;
        self.maximized_pane = None;
        self.confirming_delete_space = None;
        self.overlay = OverlayKind::None;
        record_mru_tab(&mut self.mru_tabs, space_id, new_tab_id);

        for (pane_id, _) in &created_panes {
            self.ensure_pane_spawned(*pane_id, window, cx);
        }
        self.focus_active_terminal(window, cx);
        self.schedule_persist(cx);
        if self.dev_hud_open {
            self.dev_hud
                .record_action(format!("ApplyLayout({})", layout.name));
        }
        cx.notify();
    }

    pub fn run_quick_task_in_terminal(
        &mut self,
        task: QuickTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = OverlayKind::None;
        self.active_primary_view = None;
        self.maximized_pane = None;

        // Reuse focused terminal pane if it is a live primary-screen terminal, otherwise any live
        // primary-screen terminal pane in the active tab, otherwise split a fresh terminal pane.
        let is_reusable_terminal = |pid: &PaneId| -> bool {
            matches!(
                self.model.panes.get(pid),
                Some(PaneDescriptor::Terminal { .. })
            ) && self.pane_sessions.get(pid).is_some_and(|s| {
                let s = s.read(cx);
                s.exited.is_none() && !s.engine.is_alt_screen()
            })
        };
        let target_pane = self.model.active_tab().and_then(|tab| {
            let focused = tab.focused_pane_id;
            if is_reusable_terminal(&focused) {
                Some(focused)
            } else {
                tab.pane_ids().into_iter().find(|pid| is_reusable_terminal(pid))
            }
        });

        let pane_id = if let Some(existing) = target_pane {
            self.model.focus_pane(existing);
            self.ensure_pane_spawned(existing, window, cx);
            Some(existing)
        } else {
            let cwd = self
                .model
                .active_space()
                .map(|s| s.root_dir.clone())
                .unwrap_or_else(|| self.model.focused_pane_cwd());
            let desc = PaneDescriptor::terminal(cwd);
            if let Some(new_pane) = self
                .model
                .split_active_pane_with(SplitAxis::Horizontal, desc)
            {
                self.ensure_pane_spawned(new_pane, window, cx);
                Some(new_pane)
            } else if let Some((_, new_pane)) =
                self.model.create_tab(self.model.active_space_id, None)
            {
                self.ensure_pane_spawned(new_pane, window, cx);
                Some(new_pane)
            } else {
                None
            }
        };

        if let Some(pid) = pane_id {
            if let Some(PaneSurface::Terminal(view)) = self.pane_surfaces.get(&pid).cloned() {
                view.update(cx, |tv, cx| tv.send_command_line(&task.command, cx));
            } else if let Some(session) = self.pane_sessions.get(&pid) {
                let line = format!("{}\r", task.command);
                session.read(cx).engine.write_bytes(line.as_bytes());
            }
        }

        self.focus_active_terminal(window, cx);
        self.schedule_persist(cx);
        if self.dev_hud_open {
            self.dev_hud
                .record_action(format!("QuickTask({})", task.label));
        }
        cx.notify();
    }

    pub fn attach_tmux_session(
        &mut self,
        session_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let attach_cmd = match build_tmux_attach_command(&session_name) {
            Ok(cmd) => cmd,
            Err(err) => {
                self.tmux_error = Some(err);
                cx.notify();
                return;
            }
        };

        self.overlay = OverlayKind::None;
        self.active_primary_view = None;
        self.maximized_pane = None;

        let cwd = self
            .model
            .active_space()
            .map(|s| s.root_dir.clone())
            .unwrap_or_else(|| self.model.focused_pane_cwd());
        let shell = cx
            .global::<AppThemeState>()
            .settings
            .default_shell
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "/bin/zsh".to_string());

        let desc = PaneDescriptor::Terminal {
            cwd,
            shell: None,
            command: Some(vec![shell, "-lc".to_string(), attach_cmd]),
        };

        let pane_id = if let Some(new_pane) = self
            .model
            .split_active_pane_with(SplitAxis::Horizontal, desc.clone())
        {
            Some(new_pane)
        } else {
            let space_id = self.model.active_space_id;
            let pid = PaneId::new();
            self.model.panes.insert(pid, desc);
            let mut tab = Tab::new(pid);
            tab.custom_title = Some(format!("tmux: {session_name}"));
            let tab_id = tab.id;
            if let Some(space) = self.model.spaces.iter_mut().find(|s| s.id == space_id) {
                space.tabs.push(tab);
                space.active_tab_id = Some(tab_id);
                record_mru_tab(&mut self.mru_tabs, space_id, tab_id);
                Some(pid)
            } else {
                self.model.panes.remove(&pid);
                None
            }
        };

        if let Some(pid) = pane_id {
            self.ensure_pane_spawned(pid, window, cx);
        }

        self.focus_active_terminal(window, cx);
        self.schedule_persist(cx);
        if self.dev_hud_open {
            self.dev_hud
                .record_action(format!("TmuxAttach({session_name})"));
        }
        cx.notify();
    }

    pub fn mutate_settings(&mut self, mutate: impl FnOnce(&mut AppSettings), cx: &mut Context<Self>) {
        let prev_shell = cx.global::<AppThemeState>().settings.default_shell.clone();
        let prev_agent_config = cx.global::<AppThemeState>().settings.agent_config.clone();
        let prev_pi = prev_agent_config.pi.clone();
        let prev_prompt = cx.global::<AppThemeState>().settings.prompt.clone();
        let prev_runtime =
            TerminalRuntimeOptions::from_settings(&cx.global::<AppThemeState>().settings);
        cx.global_mut::<AppThemeState>().update(mutate);
        let next_settings = cx.global::<AppThemeState>().settings.clone();
        crate::theme::sync_bezel_theme(&next_settings, cx);
        cx.refresh_windows();
        let next_runtime = TerminalRuntimeOptions::from_settings(&next_settings);
        if prev_runtime != next_runtime {
            for session in self.pane_sessions.values() {
                session.read(cx).engine.apply_options(next_runtime.clone());
            }
        }
        if prev_prompt != next_settings.prompt {
            let prompt_to_write = next_settings.prompt.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = term_core::write_native_prompt_config(&prompt_to_write);
                    let _ = term_core::write_native_prompt_env(&prompt_to_write);
                })
                .detach();
        }
        if prev_shell != next_settings.default_shell {
            self.refresh_shell_status(cx);
        }
        if prev_agent_config != next_settings.agent_config {
            let next_agent_config = next_settings.agent_config.clone();
            let whiteboard_views: Vec<Entity<WhiteboardView>> = self
                .pane_surfaces
                .values()
                .chain(self.primary_view_surfaces.values())
                .filter_map(|surface| match surface {
                    PaneSurface::Whiteboard(view) => Some(view.clone()),
                    _ => None,
                })
                .collect();
            for view in whiteboard_views {
                let cfg = next_agent_config.clone();
                view.update(cx, |wb, cx| wb.set_agent_config(cfg, cx));
            }
        }
        let next_pi = &next_settings.agent_config.pi;
        if *next_pi != prev_pi {
            let _ = term_core::write_emu_settings_overlay(next_pi);
        }
        if next_pi.sync_to_pi_json && *next_pi != prev_pi {
            self.sync_pi_settings_now(cx);
        }
        self.schedule_persist(cx);
        cx.notify();
    }

    pub fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = OverlayKind::None;
        match action {
            PaletteAction::NewAgent(backend) => {
                self.active_primary_view = None;
                self.spawn_agent_pane(backend, window, cx);
            }
            PaletteAction::OpenDiffSplit => {
                self.activate_extension("builtin.diff", false, window, cx)
            }
            PaletteAction::OpenFileExplorerSplit => {
                self.activate_extension("builtin.files", false, window, cx)
            }
            PaletteAction::OpenWorktreesSplit => {
                self.activate_extension("builtin.worktrees", false, window, cx)
            }
            PaletteAction::OpenKanban => self.activate_extension("builtin.kanban", false, window, cx),
            PaletteAction::OpenKanbanSplit => {
                self.activate_extension("builtin.kanban", true, window, cx)
            }
            PaletteAction::OpenDesignStudioSplit => {
                self.activate_extension("builtin.designs", false, window, cx)
            }
            PaletteAction::OpenWhiteboardSplit => self.activate_extension(
                PrimaryViewKind::Whiteboard.extension_id(),
                false,
                window,
                cx,
            ),
            PaletteAction::OpenApiClientSplit => self.activate_extension(
                PrimaryViewKind::ApiClient.extension_id(),
                false,
                window,
                cx,
            ),
            PaletteAction::OpenDbClientSplit => self.activate_extension(
                PrimaryViewKind::DbClient.extension_id(),
                false,
                window,
                cx,
            ),
            PaletteAction::OpenMarkdownSplit => {
                self.activate_extension("builtin.markdown", false, window, cx)
            }
            PaletteAction::OpenBrowserSplit => {
                self.activate_extension("builtin.browser", false, window, cx)
            }
            PaletteAction::OpenScmSplit => {
                self.activate_extension("builtin.scm", false, window, cx)
            }
            PaletteAction::OpenCodeEditorSplit => {
                self.activate_extension("builtin.editor", false, window, cx)
            }
            PaletteAction::OpenProjectSearchSplit => {
                self.activate_extension("builtin.search", false, window, cx)
            }
            PaletteAction::OpenInboxSplit => {
                self.activate_extension("builtin.inbox", false, window, cx)
            }
            PaletteAction::OpenAutomationsSplit => {
                self.activate_extension("builtin.automations", false, window, cx)
            }
            PaletteAction::OpenFileInEditor(path) => {
                self.active_primary_view = None;
                self.open_file_in_code_editor(path, Some(1), window, cx);
            }
            PaletteAction::OpenExtension(ext_id) => {
                self.activate_extension(&ext_id, false, window, cx);
            }
            PaletteAction::NewWorktreeSpace => {
                self.open_new_space_modal_with_worktree(true, window, cx)
            }
            PaletteAction::NewTab => self.spawn_new_tab_in_active_space(window, cx),
            PaletteAction::NextTab => self.cycle_tab(1, window, cx),
            PaletteAction::PrevTab => self.cycle_tab(-1, window, cx),
            PaletteAction::MruSwitchTab => self.mru_switch_tab(window, cx),
            PaletteAction::ToggleMaximizePane => {
                if self.active_primary_view.is_none() {
                    if let Some(max_id) = self.maximized_pane {
                        self.toggle_maximize_pane(max_id, window, cx);
                    } else if let Some(pane_id) = self.model.focused_pane_id() {
                        self.toggle_maximize_pane(pane_id, window, cx);
                    } else {
                        self.focus_active_terminal(window, cx);
                    }
                } else {
                    self.focus_active_terminal(window, cx);
                }
            }
            PaletteAction::SplitRight => self.split_focused_pane(SplitAxis::Horizontal, window, cx),
            PaletteAction::SplitDown => self.split_focused_pane(SplitAxis::Vertical, window, cx),
            PaletteAction::SwapPaneLeft => self.swap_pane_direction(Direction::Left, window, cx),
            PaletteAction::SwapPaneRight => self.swap_pane_direction(Direction::Right, window, cx),
            PaletteAction::SwapPaneUp => self.swap_pane_direction(Direction::Up, window, cx),
            PaletteAction::SwapPaneDown => self.swap_pane_direction(Direction::Down, window, cx),
            PaletteAction::NewSpace => self.open_new_space_modal(window, cx),
            PaletteAction::ToggleSidebar => {
                self.toggle_sidebar(window, cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::ToggleFind => self.toggle_find_in_focused_pane(window, cx),
            PaletteAction::ToggleSettings => self.toggle_settings(window, cx),
            PaletteAction::ToggleNotifications => self.toggle_notifications(window, cx),
            PaletteAction::ToggleDevHud => {
                self.toggle_dev_hud(cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::OpenLayoutsModal => {
                self.open_layouts_modal(LayoutsModalTab::Layouts, false, window, cx);
            }
            PaletteAction::SaveCurrentLayout => {
                self.open_layouts_modal(LayoutsModalTab::Layouts, true, window, cx);
            }
            PaletteAction::ToggleTerminalIdeComposer => {
                self.toggle_terminal_ide_composer(cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::ZoomIn => {
                self.step_app_zoom(APP_ZOOM_STEP, window, cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::ZoomOut => {
                self.step_app_zoom(-APP_ZOOM_STEP, window, cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::ResetZoom => {
                self.reset_app_zoom(window, cx);
                self.focus_active_terminal(window, cx);
            }
            PaletteAction::SelectSpace(space_id) => {
                self.active_primary_view = None;
                self.maximized_pane = None;
                self.model.select_space(space_id);
                self.focus_active_terminal(window, cx);
                self.refresh_titlebar_diff_stats(cx);
                self.schedule_persist(cx);
            }
            PaletteAction::SelectTab(space_id, tab_id) => {
                self.select_tab(space_id, tab_id, window, cx);
            }
        }
    }

    // ---- Root Keyboard & Drag Cleanup Handlers ----

    fn handle_root_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dev_hud_open {
            self.dev_hud
                .record_keystroke(format_dev_hud_keystroke(&event.keystroke));
            cx.notify();
        }
    }

    fn handle_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            if matches!(self.overlay, OverlayKind::Settings) && close_pi_settings_transient_ui(0) {
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.pane_launcher_popup.get().is_some() {
                bezel::ui::popover::close_popup(self, cx, |v| &mut v.pane_launcher_popup);
                cx.stop_propagation();
                return;
            }
            if self.confirming_delete_space.take().is_some() {
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.active_split_resize.take().is_some()
                || self.dragged_pane_source.take().is_some()
                || self.pane_drop_target.take().is_some()
            {
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.is_overlay_open() {
                self.close_overlay(window, cx);
                cx.stop_propagation();
                return;
            }
            if self.active_primary_view.is_some() {
                self.exit_primary_view(window, cx);
                cx.stop_propagation();
                return;
            }
            if self.maximized_pane.take().is_some() {
                cx.notify();
                cx.stop_propagation();
            }
        }
    }

    fn handle_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((split_id, axis)) = self.active_split_resize else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.active_split_resize = None;
            self.schedule_persist(cx);
            cx.notify();
            return;
        }
        let bounds = self.split_bounds.borrow().get(&split_id).copied();
        let Some(bounds) = bounds else {
            return;
        };
        let next_ratio = match axis {
            SplitAxis::Horizontal => {
                let width = f32::from(bounds.size.width).max(1.0);
                (f32::from(event.position.x) - f32::from(bounds.origin.x)) / width
            }
            SplitAxis::Vertical => {
                let height = f32::from(bounds.size.height).max(1.0);
                (f32::from(event.position.y) - f32::from(bounds.origin.y)) / height
            }
        };
        self.update_split_ratio_live(
            split_id,
            next_ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
            cx,
        );
    }

    fn handle_root_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let finished_resize = self.active_split_resize.take().is_some();
        let finished_drag = self.dragged_pane_source.take().is_some()
            || self.pane_drop_target.take().is_some();
        if finished_resize {
            self.schedule_persist(cx);
        }
        if finished_resize || finished_drag {
            cx.notify();
        }
    }

    // ---- GPUI Action Bindings (Modal-safe, routed through 3-Tier model) ----

    fn act_new_agent_pane(
        &mut self,
        _: &NewAgentPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.spawn_new_agent_tab_in_active_space(window, cx);
        }
    }

    fn act_open_diff_pane(
        &mut self,
        _: &OpenDiffPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.diff", false, window, cx);
        }
    }

    fn act_open_file_explorer_pane(
        &mut self,
        _: &OpenFileExplorerPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.files", false, window, cx);
        }
    }

    fn act_open_worktrees_pane(
        &mut self,
        _: &OpenWorktreesPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.worktrees", false, window, cx);
        }
    }

    fn act_open_kanban_pane(
        &mut self,
        _: &OpenKanbanPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.kanban", false, window, cx);
        }
    }

    fn act_open_design_studio_pane(
        &mut self,
        _: &OpenDesignStudioPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.designs", false, window, cx);
        }
    }

    fn act_toggle_whiteboard(
        &mut self,
        _: &ToggleWhiteboard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension(PrimaryViewKind::Whiteboard.extension_id(), false, window, cx);
        }
    }

    fn act_open_api_client_pane(
        &mut self,
        _: &OpenApiClientPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension(PrimaryViewKind::ApiClient.extension_id(), false, window, cx);
        }
    }

    fn act_open_db_client_pane(
        &mut self,
        _: &OpenDbClientPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension(PrimaryViewKind::DbClient.extension_id(), false, window, cx);
        }
    }

    fn act_open_markdown_pane(
        &mut self,
        _: &OpenMarkdownPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.markdown", false, window, cx);
        }
    }

    fn act_open_browser_pane(
        &mut self,
        _: &OpenBrowserPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.browser", false, window, cx);
        }
    }

    fn act_open_scm_pane(
        &mut self,
        _: &OpenScmPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.scm", false, window, cx);
        }
    }

    fn act_open_code_editor_pane(
        &mut self,
        _: &OpenCodeEditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.editor", false, window, cx);
        }
    }

    fn act_open_project_search_pane(
        &mut self,
        _: &OpenProjectSearchPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.search", false, window, cx);
        }
    }

    fn act_open_inbox_pane(
        &mut self,
        _: &OpenInboxPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.inbox", false, window, cx);
        }
    }

    fn act_open_automations_pane(
        &mut self,
        _: &OpenAutomationsPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() {
            self.activate_extension("builtin.automations", false, window, cx);
        }
    }

    fn act_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.spawn_new_tab_in_active_space(window, cx);
        }
    }

    fn act_close_pane(&mut self, _: &ClosePane, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            if self.active_primary_view.is_some() {
                self.exit_primary_view(window, cx);
                return;
            }
            self.maximized_pane = None;
            self.close_focused_pane(window, cx);
        }
    }

    fn act_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            let space_id = self.model.active_space_id;
            if let Some(tab_id) = self.model.active_tab().map(|tab| tab.id) {
                self.close_tab(space_id, tab_id, window, cx);
            }
        }
    }

    fn act_split_right(&mut self, _: &SplitRight, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.split_focused_pane(SplitAxis::Horizontal, window, cx);
        }
    }

    fn act_split_down(&mut self, _: &SplitDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.split_focused_pane(SplitAxis::Vertical, window, cx);
        }
    }

    fn act_toggle_maximize_pane(
        &mut self,
        _: &ToggleMaximizePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_overlay_open() && self.active_primary_view.is_none() {
            if let Some(max_id) = self.maximized_pane {
                self.toggle_maximize_pane(max_id, window, cx);
            } else if let Some(pane_id) = self.model.focused_pane_id() {
                self.toggle_maximize_pane(pane_id, window, cx);
            }
        }
    }

    fn act_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.cycle_tab(1, window, cx);
        }
    }

    fn act_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.cycle_tab(-1, window, cx);
        }
    }

    fn act_mru_switch_tab(&mut self, _: &MruSwitchTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.mru_switch_tab(window, cx);
        }
    }

    fn act_focus_left(&mut self, _: &FocusPaneLeft, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.focus_direction(Direction::Left, window, cx);
        }
    }

    fn act_focus_right(&mut self, _: &FocusPaneRight, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.focus_direction(Direction::Right, window, cx);
        }
    }

    fn act_focus_up(&mut self, _: &FocusPaneUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.focus_direction(Direction::Up, window, cx);
        }
    }

    fn act_focus_down(&mut self, _: &FocusPaneDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.focus_direction(Direction::Down, window, cx);
        }
    }

    fn act_swap_left(&mut self, _: &SwapPaneLeft, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.swap_pane_direction(Direction::Left, window, cx);
        }
    }

    fn act_swap_right(&mut self, _: &SwapPaneRight, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.swap_pane_direction(Direction::Right, window, cx);
        }
    }

    fn act_swap_up(&mut self, _: &SwapPaneUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.swap_pane_direction(Direction::Up, window, cx);
        }
    }

    fn act_swap_down(&mut self, _: &SwapPaneDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.swap_pane_direction(Direction::Down, window, cx);
        }
    }

    fn act_select_tab_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() {
            self.select_tab_index(index, window, cx);
        }
    }

    fn act_prev_space(&mut self, _: &PrevSpace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() && self.model.cycle_space(-1).is_some() {
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.confirming_delete_space = None;
            self.focus_active_terminal(window, cx);
            self.refresh_titlebar_diff_stats(cx);
            self.schedule_persist(cx);
        }
    }

    fn act_next_space(&mut self, _: &NextSpace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_overlay_open() && self.model.cycle_space(1).is_some() {
            self.active_primary_view = None;
            self.maximized_pane = None;
            self.confirming_delete_space = None;
            self.focus_active_terminal(window, cx);
            self.refresh_titlebar_diff_stats(cx);
            self.schedule_persist(cx);
        }
    }

    fn act_new_space(&mut self, _: &NewSpace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_space_modal(window, cx);
    }

    fn act_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar(window, cx);
    }

    fn act_toggle_find(&mut self, _: &ToggleFind, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_find_in_focused_pane(window, cx);
    }

    fn act_toggle_palette(
        &mut self,
        _: &ToggleCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_command_palette(window, cx);
    }

    fn act_toggle_settings(
        &mut self,
        _: &ToggleSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_settings(window, cx);
    }

    fn act_toggle_notifications(
        &mut self,
        _: &ToggleNotifications,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_notifications(window, cx);
    }

    fn act_toggle_dev_hud(
        &mut self,
        _: &ToggleDevHud,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_dev_hud(cx);
    }

    fn act_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, OverlayKind::Settings) && close_pi_settings_transient_ui(0) {
            cx.notify();
            return;
        }
        if self.is_overlay_open() {
            self.close_overlay(window, cx);
        } else {
            cx.propagate();
        }
    }

    pub fn step_app_zoom(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.mutate_settings(|settings| settings.step_app_zoom(delta), cx);
        let zoom = cx.global::<AppThemeState>().settings.app_zoom;
        window.set_rem_size(gpui::px(16.0 * zoom));
        window.refresh();
    }

    pub fn reset_app_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mutate_settings(AppSettings::reset_app_zoom, cx);
        let zoom = cx.global::<AppThemeState>().settings.app_zoom;
        window.set_rem_size(gpui::px(16.0 * zoom));
        window.refresh();
    }

    fn act_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        self.step_app_zoom(APP_ZOOM_STEP, window, cx);
    }

    fn act_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        self.step_app_zoom(-APP_ZOOM_STEP, window, cx);
    }

    fn act_reset_zoom(&mut self, _: &ResetZoom, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_app_zoom(window, cx);
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = BezelTheme::of(cx).clone();
        let settings_snapshot = cx.global::<AppThemeState>().settings.clone();
        let window_opacity = settings_snapshot.window_opacity;
        let app_zoom_pct = settings_snapshot.app_zoom_percent();
        let bar_bg = if bt.vibrancy && window_opacity < 0.99 {
            gpui::transparent_black()
        } else {
            bt.surface
        };

        let hover_bg = bt.element_hover;
        let text_color = bt.text;
        let active_space = self.model.active_space();
        let space_dir = active_space.map(|space| space.root_dir.clone());
        let git_branch = active_space
            .and_then(|space| space.git.as_ref())
            .and_then(|git| git.branch.clone());
        let diff_stats = self.titlebar_diff_stats;
        let ssh_host = self.active_space_ssh_host();

        let (attention_panes, working_panes, agent_panes) =
            self.collect_attention_and_working_panes();
        let attention_count = attention_panes.len();
        let working_count = working_panes.len();
        let agent_count = agent_panes.len();
        let unread_count = self.activity.unread_count();

        let activity_pill = if attention_count > 0 && working_count > 0 {
            Some((
                bt.warning,
                SharedString::from(format!(
                    "{attention_count} attention · {working_count} running"
                )),
                bt.text,
            ))
        } else if attention_count > 0 {
            Some((
                bt.warning,
                SharedString::from(format!("{attention_count} attention")),
                bt.text,
            ))
        } else if working_count > 0 {
            Some((
                bt.busy,
                SharedString::from(format!("{working_count} running")),
                bt.text,
            ))
        } else if unread_count > 0 {
            Some((
                bt.warning,
                SharedString::from(format!("{unread_count} unread")),
                bt.text,
            ))
        } else if agent_count > 0 {
            let label = if agent_count == 1 {
                "1 agent".to_string()
            } else {
                format!("{agent_count} agents")
            };
            Some((bt.text_faint, SharedString::from(label), bt.text_muted))
        } else {
            None
        };

        let active_pane_count = self
            .model
            .active_tab()
            .map(|tab| tab.pane_ids().len())
            .unwrap_or(0);
        let focused_pane_id = self.model.focused_pane_id();
        let maximized_pane = self.maximized_pane;
        let primary_view_open = self.active_primary_view.is_some();

        div()
            .id("workspace-status-bar")
            .h(px(28.0))
            .w_full()
            .flex_none()
            .bg(bar_bg)
            .border_t_1()
            .border_color(bt.border_faint)
            .px(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .font_family(bt.font_sans.clone())
            .text_size(px(11.0))
            .text_color(bt.text_muted)
            // Left cluster: SSH indicator, compact Space directory path, Git branch & diffstat
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(ssh_host, |el, host| {
                        el.child(
                            div()
                                .id("status-bar-ssh")
                                .h(px(17.0))
                                .px(px(6.0))
                                .rounded(px(4.0))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    bicons::icon(glyph::Server)
                                        .size(px(10.5))
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .whitespace_nowrap()
                                        .child(format!("SSH · {host}")),
                                ),
                        )
                    })
                    .when_some(space_dir, |el, dir| {
                        let compact = compact_home_path(&dir);
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .min_w_0()
                                .child(
                                    bicons::icon(glyph::Folder)
                                        .size(px(11.0))
                                        .flex_none()
                                        .text_color(bt.text_faint),
                                )
                                .child(
                                    bt.status_path("status-bar-space-path", &dir, compact)
                                        .flex_initial()
                                        .max_w(px(280.0))
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .hover(move |s| s.text_color(text_color)),
                                ),
                        )
                    })
                    .when(git_branch.is_some() || diff_stats.is_some(), |el| {
                        el.child(
                            div()
                                .id("status-bar-git")
                                .h(px(18.0))
                                .px(px(5.0))
                                .rounded(px(4.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::with_keystroke(
                                        "Toggle Git panel",
                                        "⌘⇧S",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.activate_extension("builtin.scm", false, window, cx);
                                    cx.stop_propagation();
                                }))
                                .when_some(git_branch, |git_el, branch| {
                                    git_el
                                        .child(
                                            bicons::icon(glyph::GitBranch)
                                                .size(px(11.0))
                                                .flex_none()
                                                .text_color(bt.text_faint),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(140.0))
                                                .truncate()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(11.0))
                                                .text_color(bt.text_muted)
                                                .child(branch),
                                        )
                                })
                                .when_some(diff_stats, |git_el, (add, del)| {
                                    git_el
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.diff_add)
                                                .whitespace_nowrap()
                                                .child(format!("+{add}")),
                                        )
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.diff_del)
                                                .whitespace_nowrap()
                                                .child(format!("-{del}")),
                                        )
                                }),
                        )
                    }),
            )
            // Right cluster: live running/attention summary pill, split pane count / Maximized badge, ⌘K palette
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .when_some(activity_pill, |el, (dot_color, label, label_color)| {
                        el.child(
                            div()
                                .id("status-bar-activity-pill")
                                .h(px(18.0))
                                .px(px(6.0))
                                .rounded(px(4.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::text(
                                        "Jump to next active or attention pane",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.jump_to_next_attention_or_working_pane(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(status_dot(dot_color))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(label_color)
                                        .whitespace_nowrap()
                                        .child(label),
                                ),
                        )
                    })
                    .when(!primary_view_open, |el| {
                        if let Some(max_id) = maximized_pane.filter(|_| active_pane_count > 1) {
                            let raised_hover_bg = bt.surface_raised_hover;
                            el.child(
                                div()
                                    .id("status-bar-maximized")
                                    .h(px(18.0))
                                    .px(px(6.0))
                                    .rounded(px(4.0))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(raised_hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::with_keystroke(
                                            "Restore split layout",
                                            "⌘⇧↵",
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_maximize_pane(max_id, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Minimize2)
                                            .size(px(10.5))
                                            .text_color(bt.text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text)
                                            .whitespace_nowrap()
                                            .child("Maximized"),
                                    ),
                            )
                        } else if active_pane_count > 0 {
                            let pane_label = if active_pane_count == 1 {
                                "1 pane".to_string()
                            } else {
                                format!("{active_pane_count} panes")
                            };
                            let can_zoom = active_pane_count > 1 && focused_pane_id.is_some();
                            el.child(
                                div()
                                    .id("status-bar-pane-count")
                                    .h(px(18.0))
                                    .px(px(5.0))
                                    .rounded(px(4.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .when(can_zoom, |btn| {
                                        let target_pane = focused_pane_id;
                                        btn.cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .tooltip(|window, cx| {
                                                Tooltip::with_keystroke(
                                                    "Maximize focused pane",
                                                    "⌘⇧↵",
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(pid) = target_pane {
                                                    this.toggle_maximize_pane(pid, window, cx);
                                                }
                                                cx.stop_propagation();
                                            }))
                                    })
                                    .child(
                                        bicons::icon(glyph::Columns2)
                                            .size(px(10.5))
                                            .text_color(bt.text_faint),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(bt.text_muted)
                                            .whitespace_nowrap()
                                            .child(pane_label),
                                    ),
                            )
                        } else {
                            el
                        }
                    })
                    .when(app_zoom_pct != 100, |el| {
                        let raised_hover_bg = bt.surface_raised_hover;
                        el.child(
                            div()
                                .id("status-bar-zoom-pill")
                                .h(px(18.0))
                                .rounded(px(4.0))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .flex_none()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .id("status-bar-zoom-out")
                                        .h_full()
                                        .px(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .hover(move |s| s.bg(raised_hover_bg).text_color(text_color))
                                        .tooltip(|window, cx| {
                                            Tooltip::with_keystroke(
                                                "Zoom Out",
                                                "⌘-",
                                                window,
                                                cx,
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.step_app_zoom(-APP_ZOOM_STEP, window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child("−"),
                                )
                                .child(
                                    div()
                                        .id("status-bar-zoom-reset")
                                        .h_full()
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .hover(move |s| s.bg(raised_hover_bg))
                                        .tooltip(|window, cx| {
                                            Tooltip::with_keystroke(
                                                "Reset App Zoom to 100%",
                                                "⌘0",
                                                window,
                                                cx,
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reset_app_zoom(window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(format!("{app_zoom_pct}%")),
                                )
                                .child(
                                    div()
                                        .id("status-bar-zoom-in")
                                        .h_full()
                                        .px(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .hover(move |s| s.bg(raised_hover_bg).text_color(text_color))
                                        .tooltip(|window, cx| {
                                            Tooltip::with_keystroke(
                                                "Zoom In",
                                                "⌘+",
                                                window,
                                                cx,
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.step_app_zoom(APP_ZOOM_STEP, window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child("+"),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("status-bar-palette")
                            .h(px(18.0))
                            .px(px(5.0))
                            .rounded(px(4.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                            .tooltip(|window, cx| {
                                Tooltip::with_keystroke("Command Palette", "⌘K", window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                                cx.stop_propagation();
                            }))
                            .child("⌘K"),
                    ),
            )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep native macOS WKWebView subviews hidden whenever obscured by overlays,
        // Primary Views, maximized other panes, or inactive tabs/spaces.
        let active_tab_pane_ids = self
            .model
            .active_tab()
            .map(term_core::Tab::pane_ids)
            .unwrap_or_default();
        let browser_panes: Vec<(PaneId, Entity<BrowserView>)> = self
            .pane_surfaces
            .iter()
            .filter_map(|(pid, surface)| match surface {
                PaneSurface::Browser(view) => Some((*pid, view.clone())),
                _ => None,
            })
            .collect();
        let design_panes: Vec<(PaneId, Entity<DesignStudioView>)> = self
            .pane_surfaces
            .iter()
            .filter_map(|(pid, surface)| match surface {
                PaneSurface::DesignStudio(view) => Some((*pid, view.clone())),
                _ => None,
            })
            .collect();
        let primary_browser_panes: Vec<((SpaceId, PrimaryViewKind), Entity<BrowserView>)> = self
            .primary_view_surfaces
            .iter()
            .filter_map(|(key, surface)| match surface {
                PaneSurface::Browser(view) => Some((key.clone(), view.clone())),
                _ => None,
            })
            .collect();
        let primary_design_panes: Vec<((SpaceId, PrimaryViewKind), Entity<DesignStudioView>)> = self
            .primary_view_surfaces
            .iter()
            .filter_map(|(key, surface)| match surface {
                PaneSurface::DesignStudio(view) => Some((key.clone(), view.clone())),
                _ => None,
            })
            .collect();
        let overlay_open = self.is_overlay_open();
        let primary_view_open = self.active_primary_view.is_some();
        let pane_launcher_open =
            !overlay_open && !primary_view_open && self.pane_launcher_popup.get().is_some();
        let active_primary_view = self.active_primary_view.clone();
        let active_space_id = self.model.active_space_id;
        let maximized_pane = self.maximized_pane;
        let active_split_resize_none = self.active_split_resize.is_none();
        let dragged_pane_source_none = self.dragged_pane_source.is_none();
        let no_active_drag = !cx.has_active_drag();
        if no_active_drag && self.dragging_sidebar {
            self.dragging_sidebar = false;
        }
        for (pid, view) in browser_panes {
            let visible = !overlay_open
                && !pane_launcher_open
                && !primary_view_open
                && active_split_resize_none
                && dragged_pane_source_none
                && no_active_drag
                && active_tab_pane_ids.contains(&pid)
                && (maximized_pane.is_none() || maximized_pane == Some(pid));
            view.update(cx, |bv, cx| bv.set_host_visible(visible, cx));
        }
        for ((sid, kind), view) in primary_browser_panes {
            let visible = !overlay_open
                && !pane_launcher_open
                && active_split_resize_none
                && dragged_pane_source_none
                && no_active_drag
                && active_primary_view.as_ref() == Some(&kind)
                && active_space_id == sid;
            view.update(cx, |bv, cx| bv.set_host_visible(visible, cx));
        }
        for (pid, view) in design_panes {
            let visible = !overlay_open
                && !pane_launcher_open
                && !primary_view_open
                && active_split_resize_none
                && dragged_pane_source_none
                && no_active_drag
                && active_tab_pane_ids.contains(&pid)
                && (maximized_pane.is_none() || maximized_pane == Some(pid));
            view.update(cx, |dv, cx| dv.set_host_visible(visible, cx));
        }
        for ((sid, kind), view) in primary_design_panes {
            let visible = !overlay_open
                && !pane_launcher_open
                && active_split_resize_none
                && dragged_pane_source_none
                && no_active_drag
                && active_primary_view.as_ref() == Some(&kind)
                && active_space_id == sid;
            view.update(cx, |dv, cx| dv.set_host_visible(visible, cx));
        }

        let bt = BezelTheme::of(cx).clone();
        let settings = cx.global::<AppThemeState>().settings.clone();
        crate::theme::set_app_zoom_atomic(settings.app_zoom);
        let target_rem = 16.0 * crate::theme::app_zoom();
        if (f32::from(window.rem_size()) - target_rem).abs() > 0.05 {
            window.set_rem_size(gpui::px(target_rem));
        }
        let window_opacity = settings.window_opacity;
        let vibrant_shell = bt.vibrancy && window_opacity < 0.99;
        // Single unified frosted-glass shell tint so titlebar, rail, and sidebar
        // never double-stack opacity into a muddy slab.
        let root_bg = if vibrant_shell {
            let glass_alpha = (window_opacity * 0.62).clamp(0.20, 0.78);
            bt.vibrancy_tone.opacity(glass_alpha)
        } else {
            bt.surface
        };
        let has_framed_panes = !primary_view_open
            && (settings.pane_margin > 0.5 || active_tab_pane_ids.len() > 1);
        // Terminal cards and agents supply their own tint even without a frame.
        let pane_supplies_background = !primary_view_open
            && active_tab_pane_ids.first().is_some_and(|id| {
                matches!(
                    self.model.panes.get(id),
                    Some(PaneDescriptor::Agent { .. } | PaneDescriptor::Terminal { .. })
                )
            });
        let main_canvas_bg = if has_framed_panes || pane_supplies_background {
            // Inherit the exact same unified shell color as the top bar and sidebar so
            // gutters around & between panes never differentiate awkwardly.
            gpui::transparent_black()
        } else {
            bt.bg
        };

        let mut root = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(root_bg)
            .text_color(bt.text)
            .font_family(bt.font_sans.clone())
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .capture_any_mouse_down(|_, window, _| {
                crate::macos_webview::focus_parent_window_view(window);
            })
            .on_action(cx.listener(Self::act_new_agent_pane))
            .on_action(cx.listener(Self::act_open_diff_pane))
            .on_action(cx.listener(Self::act_open_file_explorer_pane))
            .on_action(cx.listener(Self::act_open_worktrees_pane))
            .on_action(cx.listener(Self::act_open_kanban_pane))
            .on_action(cx.listener(Self::act_open_design_studio_pane))
            .on_action(cx.listener(Self::act_toggle_whiteboard))
            .on_action(cx.listener(Self::act_open_api_client_pane))
            .on_action(cx.listener(Self::act_open_db_client_pane))
            .on_action(cx.listener(Self::act_open_markdown_pane))
            .on_action(cx.listener(Self::act_open_browser_pane))
            .on_action(cx.listener(Self::act_open_scm_pane))
            .on_action(cx.listener(Self::act_open_code_editor_pane))
            .on_action(cx.listener(Self::act_open_project_search_pane))
            .on_action(cx.listener(Self::act_open_inbox_pane))
            .on_action(cx.listener(Self::act_open_automations_pane))
            .on_action(cx.listener(Self::act_new_tab))
            .on_action(cx.listener(Self::act_close_pane))
            .on_action(cx.listener(Self::act_close_tab))
            .on_action(cx.listener(Self::act_split_right))
            .on_action(cx.listener(Self::act_split_down))
            .on_action(cx.listener(Self::act_toggle_maximize_pane))
            .on_action(cx.listener(Self::act_next_tab))
            .on_action(cx.listener(Self::act_prev_tab))
            .on_action(cx.listener(Self::act_mru_switch_tab))
            .on_action(cx.listener(Self::act_focus_left))
            .on_action(cx.listener(Self::act_focus_right))
            .on_action(cx.listener(Self::act_focus_up))
            .on_action(cx.listener(Self::act_focus_down))
            .on_action(cx.listener(Self::act_swap_left))
            .on_action(cx.listener(Self::act_swap_right))
            .on_action(cx.listener(Self::act_swap_up))
            .on_action(cx.listener(Self::act_swap_down))
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.act_select_tab_index(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.act_select_tab_index(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.act_select_tab_index(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.act_select_tab_index(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.act_select_tab_index(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.act_select_tab_index(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.act_select_tab_index(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.act_select_tab_index(8, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.act_select_tab_index(9, w, cx)))
            .on_action(cx.listener(Self::act_prev_space))
            .on_action(cx.listener(Self::act_next_space))
            .on_action(cx.listener(Self::act_new_space))
            .on_action(cx.listener(Self::act_toggle_sidebar))
            .on_action(cx.listener(Self::act_toggle_find))
            .on_action(cx.listener(Self::act_toggle_palette))
            .on_action(cx.listener(Self::act_toggle_settings))
            .on_action(cx.listener(Self::act_toggle_notifications))
            .on_action(cx.listener(Self::act_toggle_dev_hud))
            .on_action(cx.listener(Self::act_cancel))
            .on_action(cx.listener(Self::act_zoom_in))
            .on_action(cx.listener(Self::act_zoom_out))
            .on_action(cx.listener(Self::act_reset_zoom))
            .capture_key_down(cx.listener(Self::handle_root_capture_key_down))
            .on_key_down(cx.listener(Self::handle_root_key_down))
            .on_drag_move::<DraggedSidebar>(cx.listener(
                |this, event: &DragMoveEvent<DraggedSidebar>, _, cx| {
                    let zoom = crate::theme::app_zoom().max(0.1);
                    let next_width = ((f32::from(event.event.position.x - event.bounds.origin.x)
                        / zoom)
                        - activity_rail::ACTIVITY_RAIL_WIDTH)
                        .clamp(170.0, 360.0);
                    let width_changed = (this.model.sidebar_width - next_width).abs() > 0.5;
                    if !this.dragging_sidebar || width_changed {
                        this.dragging_sidebar = true;
                        if width_changed {
                            this.model.sidebar_width = next_width;
                            this.schedule_persist(cx);
                        }
                        cx.notify();
                    }
                },
            ))
            .on_mouse_move(cx.listener(Self::handle_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_root_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_root_mouse_up));

        if let Some((_, axis)) = self.active_split_resize {
            root = root.cursor(match axis {
                SplitAxis::Horizontal => CursorStyle::ResizeLeftRight,
                SplitAxis::Vertical => CursorStyle::ResizeUpDown,
            });
        } else if self.dragging_sidebar {
            root = root.cursor(CursorStyle::ResizeLeftRight);
        }

        // Full-width unified native macOS titlebar across the top so traffic lights
        // (Close / Minimize / Zoom) sit uninterrupted in one continuous 38px bar.
        root = root.child(titlebar::render_titlebar(self, window, cx));

        // Body row beneath titlebar: far-left Slack-style icon rail + Workspaces sidebar + main canvas
        let mut body_row = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .flex()
            .flex_row()
            .child(activity_rail::render_activity_rail(self, cx));

        if self.model.sidebar_visible {
            body_row = body_row.child(sidebar::render_sidebar(self, cx));
        }

        body_row = body_row.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(main_canvas_bg)
                .when(!has_framed_panes, |el| {
                    el.rounded_tl(px(11.0))
                        .border_t_1()
                        .border_l_1()
                        .border_color(bt.border_faint)
                })
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(split_pane::render_split_canvas(self, cx)),
                ),
        );

        // Mounted inside body_row after the right column and before overlays so it spans
        // cleanly below the titlebar without occluding the main pane or the sidebar scrollbar.
        if self.model.sidebar_visible {
            let accent = bt.accent;
            let is_dragging_sidebar = self.dragging_sidebar && cx.has_active_drag();
            body_row = body_row.child(
                div()
                    .id("sidebar-resize-handle")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(
                        activity_rail::ACTIVITY_RAIL_WIDTH + self.model.sidebar_width - 1.0,
                    ))
                    .w(px(5.0))
                    .flex()
                    .items_center()
                    .justify_start()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .group("sidebar-edge")
                    .on_drag(DraggedSidebar, |_, _, _, cx| cx.new(|_| Empty))
                    .child(
                        div()
                            .w(px(2.0))
                            .h_full()
                            .when(is_dragging_sidebar, move |s| s.bg(accent))
                            .group_hover("sidebar-edge", move |s| s.bg(accent)),
                    ),
            );
        }

        root = root.child(body_row).child(self.render_status_bar(cx));

        if let Some(overlay) = overlays::render_overlay(self, window, cx) {
            root = root.child(overlay);
        }

        if self.dev_hud_open {
            self.dev_hud.record_frame(std::time::Instant::now());
            self.dev_hud.app_zoom_pct = settings.app_zoom_percent() as u32;
            self.dev_hud.active_pane_label = if let Some(ref primary) = self.active_primary_view {
                primary.label().to_string()
            } else if let Some(pid) = self.model.focused_pane_id() {
                self.model
                    .panes
                    .get(&pid)
                    .map(pane_descriptor_hud_label)
                    .unwrap_or_else(|| "Terminal".to_string())
            } else {
                "—".to_string()
            };
            self.dev_hud.active_focus_label = match &self.overlay {
                OverlayKind::CommandPalette { .. } => "Command Palette".to_string(),
                OverlayKind::Settings => "Settings Studio".to_string(),
                OverlayKind::Notifications => "Notifications".to_string(),
                OverlayKind::NewSpace { .. } => "New Space".to_string(),
                OverlayKind::LayoutsModal { .. } => "Layouts & Tasks".to_string(),
                OverlayKind::None => {
                    if self.filter_input.focus_handle(cx).is_focused(window) {
                        "Sidebar Filter".to_string()
                    } else if self.renaming_tab.is_some() {
                        "Tab Rename".to_string()
                    } else {
                        self.dev_hud.active_pane_label.clone()
                    }
                }
            };
            let pane_count = self.model.panes.len();
            let agent_count = self
                .model
                .panes
                .values()
                .filter(|desc| matches!(desc, PaneDescriptor::Agent { .. }))
                .count();
            root = root.child(
                gpui::deferred(render_dev_hud(
                    &self.dev_hud,
                    pane_count,
                    agent_count,
                    &bt,
                    cx.listener(|this, _, _, cx| {
                        this.dev_hud_open = false;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .with_priority(2),
            );
        }

        root
    }
}

fn instantiate_layout_node(
    node: &LayoutNodeTemplate,
    root_dir: &Path,
    default_backend: AgentBackend,
    agent_cfg: &AgentHarnessSettings,
    out_panes: &mut Vec<(PaneId, PaneDescriptor)>,
) -> SplitNode {
    match node {
        LayoutNodeTemplate::Leaf(tpl) => {
            let pane_id = PaneId::new();
            let desc = match tpl {
                LayoutPaneTemplate::Agent => PaneDescriptor::Agent {
                    cwd: root_dir.to_path_buf(),
                    backend: default_backend,
                    mode: agent_cfg.default_mode,
                    effort: agent_cfg.default_effort,
                    session_id: None,
                },
                other => other.to_descriptor(root_dir.to_path_buf()),
            };
            out_panes.push((pane_id, desc));
            SplitNode::leaf(pane_id)
        }
        LayoutNodeTemplate::Split {
            horizontal,
            ratio,
            first,
            second,
        } => {
            let first_node =
                instantiate_layout_node(first, root_dir, default_backend, agent_cfg, out_panes);
            let second_node =
                instantiate_layout_node(second, root_dir, default_backend, agent_cfg, out_panes);
            let clamped = if ratio.is_finite() {
                ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
            } else {
                0.5
            };
            SplitNode::Split {
                id: SplitId::new(),
                axis: if *horizontal {
                    SplitAxis::Horizontal
                } else {
                    SplitAxis::Vertical
                },
                ratio: clamped,
                first: Box::new(first_node),
                second: Box::new(second_node),
            }
        }
    }
}

fn pane_descriptor_hud_label(desc: &PaneDescriptor) -> String {
    match desc {
        PaneDescriptor::Terminal { .. } => "Terminal".to_string(),
        PaneDescriptor::Agent { backend, .. } => format!("Agent ({})", backend.short_label()),
        PaneDescriptor::DiffView { .. } => "Git Diff".to_string(),
        PaneDescriptor::FileExplorer { .. } => "File Explorer".to_string(),
        PaneDescriptor::Worktrees { .. } => "Git".to_string(),
        PaneDescriptor::Kanban { .. } => "Kanban".to_string(),
        PaneDescriptor::DesignStudio { .. } => "Design Studio".to_string(),
        PaneDescriptor::Whiteboard { .. } => "Whiteboard".to_string(),
        PaneDescriptor::ApiClient { .. } => "API Client".to_string(),
        PaneDescriptor::DbClient { .. } => "DB Client".to_string(),
        PaneDescriptor::MarkdownEditor { .. } => "Markdown".to_string(),
        PaneDescriptor::Browser { .. } => "Browser".to_string(),
        PaneDescriptor::SourceControl { .. } => "Git".to_string(),
        PaneDescriptor::CodeEditor { .. } => "Code Editor".to_string(),
        PaneDescriptor::ProjectSearch { .. } => "Project Search".to_string(),
        PaneDescriptor::Inbox { .. } => "Inbox".to_string(),
        PaneDescriptor::Automations { .. } => "Automations".to_string(),
        PaneDescriptor::SurfaceExtension { extension_id, .. } => format!("Ext ({extension_id})"),
    }
}

fn format_dev_hud_keystroke(ks: &gpui::Keystroke) -> String {
    let mut out = String::new();
    if ks.modifiers.control {
        out.push('⌃');
    }
    if ks.modifiers.alt {
        out.push('⌥');
    }
    if ks.modifiers.shift {
        out.push('⇧');
    }
    if ks.modifiers.platform {
        out.push('⌘');
    }
    out.push_str(&ks.key);
    out
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if trimmed == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

const MAX_MRU_TABS: usize = 64;

fn find_saved_chat(model: &WorkspaceModel, id: &str) -> Option<PaneId> {
    model.panes.iter().find_map(|(&pane, desc)| match desc {
        PaneDescriptor::Agent { session_id: Some(saved), .. } if saved == id => Some(pane),
        _ => None,
    })
}

fn record_mru_tab(mru: &mut Vec<(SpaceId, TabId)>, space_id: SpaceId, tab_id: TabId) {
    let entry = (space_id, tab_id);
    if mru.first() == Some(&entry) {
        return;
    }
    mru.retain(|&item| item != entry);
    mru.insert(0, entry);
    mru.truncate(MAX_MRU_TABS);
}

fn next_cycle_tab_id(space: &Space, delta: isize) -> Option<TabId> {
    if space.tabs.len() <= 1 {
        return None;
    }
    let idx = space
        .active_tab_id
        .and_then(|id| space.tabs.iter().position(|t| t.id == id))
        .unwrap_or(0) as isize;
    let len = space.tabs.len() as isize;
    let next = (idx + delta).rem_euclid(len) as usize;
    space.tabs.get(next).map(|tab| tab.id)
}

fn resolve_mru_target(
    mru: &[(SpaceId, TabId)],
    model: &WorkspaceModel,
) -> Option<(SpaceId, TabId)> {
    let active_space_id = model.active_space_id;
    let active_tab_id = model.active_tab().map(|tab| tab.id);
    let current = active_tab_id.map(|tid| (active_space_id, tid));

    if let Some(&(sid, tid)) = mru.iter().find(|&&candidate| {
        Some(candidate) != current
            && model
                .space(candidate.0)
                .is_some_and(|space| space.tabs.iter().any(|tab| tab.id == candidate.1))
    }) {
        return Some((sid, tid));
    }

    let space = model.active_space()?;
    next_cycle_tab_id(space, 1).map(|tid| (space.id, tid))
}

fn compact_home_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn extract_ssh_host(command: &[String]) -> Option<String> {
    let bin = command.first()?;
    let bin_name = Path::new(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin.as_str());
    if bin_name != "ssh" {
        return None;
    }
    // Skip flags (and values for common ssh option flags taking an argument)
    let mut iter = command.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--" {
            return iter.next().cloned();
        }
        if let Some(short) = arg.strip_prefix('-') {
            if short.len() == 1
                && matches!(
                    short,
                    "b" | "c" | "D" | "E" | "e" | "F" | "I" | "i" | "J" | "L" | "l" | "m" | "O"
                        | "o" | "p" | "Q" | "R" | "S" | "W" | "w"
                )
            {
                let _ = iter.next();
            }
            continue;
        }
        if !arg.trim().is_empty() {
            return Some(arg.trim().to_string());
        }
    }
    None
}

fn format_pane_collection_title(custom_title: Option<&str>, pane_titles: &[String]) -> String {
    if let Some(custom) = custom_title.map(str::trim).filter(|s| !s.is_empty()) {
        return custom.to_string();
    }
    let mut distinct: Vec<&str> = Vec::new();
    for title in pane_titles {
        let trimmed = title.trim();
        if !trimmed.is_empty() && !distinct.contains(&trimmed) {
            distinct.push(trimmed);
        }
    }
    match distinct.len() {
        0 => format!("{} panes", pane_titles.len().max(1)),
        1 if pane_titles.len() > 1 => format!("{} ×{}", distinct[0], pane_titles.len()),
        1 => distinct[0].to_string(),
        2 => format!("{} + {}", distinct[0], distinct[1]),
        _ => format!("{} + {} more", distinct[0], pane_titles.len() - 1),
    }
}

fn agent_effort_for_thinking_level(level: PiThinkingLevel) -> AgentEffort {
    match level {
        PiThinkingLevel::Off | PiThinkingLevel::Minimal | PiThinkingLevel::Low => AgentEffort::Low,
        PiThinkingLevel::Medium => AgentEffort::Medium,
        PiThinkingLevel::High => AgentEffort::High,
        PiThinkingLevel::XHigh | PiThinkingLevel::Max => AgentEffort::XHigh,
    }
}

#[cfg(target_os = "macos")]
fn trigger_system_beep() {
    unsafe extern "C" {
        fn NSBeep();
    }
    // SAFETY: `NSBeep` is a standard thread-safe macOS AppKit C function taking no parameters.
    unsafe {
        NSBeep();
    }
}

#[cfg(not(target_os = "macos"))]
fn trigger_system_beep() {}

// A pane link is local session metadata, not a change to the remote ticket.
fn unlink_closed_panes(tasks: &mut [KanbanTask], closed: &[PaneId]) -> bool {
    let mut changed = false;
    for task in tasks {
        if task.linked_pane_id.is_some_and(|id| closed.contains(&id)) {
            task.linked_pane_id = None;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_agent_unlinks_only_its_cards_without_moving_them() {
        let closed = PaneId::new();
        let live = PaneId::new();
        let mut tasks = [KanbanTask::new("A", ""), KanbanTask::new("B", "")];
        tasks[0].linked_pane_id = Some(closed);
        tasks[0].column = TaskColumn::InProgress;
        tasks[1].linked_pane_id = Some(live);
        assert!(unlink_closed_panes(&mut tasks, &[closed]));
        assert_eq!(tasks[0].linked_pane_id, None);
        assert_eq!(tasks[0].column, TaskColumn::InProgress);
        assert_eq!(tasks[1].linked_pane_id, Some(live));
        assert!(!unlink_closed_panes(&mut tasks, &[closed]));
    }

    #[test]
    fn offline_tree_sitter_grammars_highlight_rust_ts_and_python() {
        bezel_syntax::grammars::install();

        let rust_spans = bezel_syntax::highlight("fn main() { let x: usize = 42; }", "rust");
        assert!(
            rust_spans.as_ref().is_some_and(|spans| !spans.is_empty()),
            "expected non-empty Rust highlight spans"
        );

        let ts_spans = bezel_syntax::highlight(
            "export const greet = (name: string): string => `hi ${name}`;",
            "typescript",
        );
        assert!(
            ts_spans.as_ref().is_some_and(|spans| !spans.is_empty()),
            "expected non-empty TypeScript highlight spans"
        );

        let py_spans = bezel_syntax::highlight("def add(a: int, b: int) -> int:\n    return a + b\n", "python");
        assert!(
            py_spans.as_ref().is_some_and(|spans| !spans.is_empty()),
            "expected non-empty Python highlight spans"
        );
    }

    #[test]
    fn new_chat_keeps_the_previous_pane_and_history_refocuses_its_workspace() {
        let root = PathBuf::from("/tmp/first");
        let mut model = WorkspaceModel::new_default(root.clone());
        let first = model.active_space_id;
        let mut chat = PaneDescriptor::agent(root.clone(), AgentBackend::Emu);
        if let PaneDescriptor::Agent { session_id, .. } = &mut chat {
            *session_id = Some("live-123".into());
        }
        let (tab, owner) = model.create_tab_with_pane(first, chat).unwrap();
        let (_, new) = model.create_tab_with_pane(first, PaneDescriptor::agent(root, AgentBackend::Emu)).unwrap();
        assert_ne!(owner, new);
        assert_eq!(model.focused_pane_id(), Some(new));
        model.create_space("other", PathBuf::from("/tmp/other"), None);
        let saved = find_saved_chat(&model, "live-123").unwrap();
        assert_eq!(saved, owner);
        assert!(model.focus_pane(saved));
        assert_eq!(model.active_space_id, first);
        assert_eq!(model.active_tab().unwrap().id, tab);
        assert!(model.panes.contains_key(&new));
        assert!(find_saved_chat(&model, "unknown").is_none());
    }

    #[test]
    fn mru_tab_history_swaps_between_two_most_recent_tabs() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/tmp"));
        let space_id = model.active_space_id;
        let tab_a = model.active_tab().map(|t| t.id).expect("initial tab");
        let (tab_b, _) = model.create_tab(space_id, None).expect("tab b");
        let (tab_c, _) = model.create_tab(space_id, None).expect("tab c");

        let mut mru = Vec::new();
        record_mru_tab(&mut mru, space_id, tab_a);
        record_mru_tab(&mut mru, space_id, tab_b);
        record_mru_tab(&mut mru, space_id, tab_c);

        assert!(model.select_tab(space_id, tab_c));
        assert_eq!(resolve_mru_target(&mru, &model), Some((space_id, tab_b)));

        // Simulate jumping to tab_b and pressing ctrl-tab again -> swaps back to tab_c
        assert!(model.select_tab(space_id, tab_b));
        record_mru_tab(&mut mru, space_id, tab_b);
        assert_eq!(resolve_mru_target(&mru, &model), Some((space_id, tab_c)));
    }

    #[test]
    fn mru_tab_falls_back_to_next_tab_when_history_has_only_active_tab() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/tmp"));
        let space_id = model.active_space_id;
        let tab_a = model.active_tab().map(|t| t.id).expect("initial tab");
        let (tab_b, _) = model.create_tab(space_id, None).expect("tab b");
        assert!(model.select_tab(space_id, tab_a));

        let mut mru = Vec::new();
        record_mru_tab(&mut mru, space_id, tab_a);
        assert_eq!(resolve_mru_target(&mru, &model), Some((space_id, tab_b)));
    }

    #[test]
    fn cycle_tab_wraps_forward_and_backward() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/tmp"));
        let space_id = model.active_space_id;
        let tab_a = model.active_tab().map(|t| t.id).expect("tab a");
        let (tab_b, _) = model.create_tab(space_id, None).expect("tab b");
        let (tab_c, _) = model.create_tab(space_id, None).expect("tab c");

        assert!(model.select_tab(space_id, tab_a));
        let space = model.active_space().expect("active space");
        assert_eq!(next_cycle_tab_id(space, 1), Some(tab_b));
        assert_eq!(next_cycle_tab_id(space, -1), Some(tab_c));
    }

    #[test]
    fn extract_ssh_host_parses_flags_and_destination() {
        let cmd = vec![
            "ssh".to_string(),
            "-t".to_string(),
            "-p".to_string(),
            "2222".to_string(),
            "dev@prod-box".to_string(),
            "cd /srv && exec $SHELL -l".to_string(),
        ];
        assert_eq!(extract_ssh_host(&cmd), Some("dev@prod-box".to_string()));
        assert_eq!(extract_ssh_host(&["zsh".to_string()]), None);
    }

    #[test]
    fn primary_view_kind_whiteboard_round_trips_extension_id() {
        assert_eq!(
            PrimaryViewKind::from_extension_id("builtin.whiteboard"),
            Some(PrimaryViewKind::Whiteboard)
        );
        assert_eq!(
            PrimaryViewKind::Whiteboard.extension_id(),
            "builtin.whiteboard"
        );
        assert_eq!(PrimaryViewKind::Whiteboard.label(), "Whiteboard");
    }

    #[test]
    fn primary_view_kind_api_and_db_client_round_trip_extension_ids() {
        assert_eq!(
            PrimaryViewKind::from_extension_id("builtin.api-client"),
            Some(PrimaryViewKind::ApiClient)
        );
        assert_eq!(
            PrimaryViewKind::ApiClient.extension_id(),
            "builtin.api-client"
        );
        assert_eq!(PrimaryViewKind::ApiClient.label(), "API Client");

        assert_eq!(
            PrimaryViewKind::from_extension_id("builtin.db-client"),
            Some(PrimaryViewKind::DbClient)
        );
        assert_eq!(
            PrimaryViewKind::DbClient.extension_id(),
            "builtin.db-client"
        );
        assert_eq!(PrimaryViewKind::DbClient.label(), "DB Client");
    }

    #[test]
    fn primary_view_kind_maps_all_rail_and_custom_extensions_to_full_pane() {
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.browser"),
            PrimaryViewKind::Browser
        );
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.editor"),
            PrimaryViewKind::CodeEditor
        );
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.files"),
            PrimaryViewKind::Files
        );
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.scm"),
            PrimaryViewKind::SourceControl
        );
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.diff"),
            PrimaryViewKind::Diff
        );
        assert_eq!(
            PrimaryViewKind::from_rail_extension_id("builtin.agent"),
            PrimaryViewKind::Agent
        );
        let custom = PrimaryViewKind::from_rail_extension_id("community.my-dashboard");
        assert_eq!(
            custom,
            PrimaryViewKind::External("community.my-dashboard".to_string())
        );
        assert_eq!(custom.extension_id(), "community.my-dashboard");
    }

    #[test]
    fn agent_effort_maps_all_thinking_levels_cleanly() {
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::Off),
            AgentEffort::Low
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::Minimal),
            AgentEffort::Low
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::Low),
            AgentEffort::Low
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::Medium),
            AgentEffort::Medium
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::High),
            AgentEffort::High
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::XHigh),
            AgentEffort::XHigh
        );
        assert_eq!(
            agent_effort_for_thinking_level(PiThinkingLevel::Max),
            AgentEffort::XHigh
        );
    }

    #[test]
    fn format_pane_collection_title_summarizes_threads_and_app_groups() {
        assert_eq!(
            format_pane_collection_title(
                Some("AIR-1310 Review"),
                &["Crisp Swift".to_string(), "diff".to_string()]
            ),
            "AIR-1310 Review"
        );
        assert_eq!(
            format_pane_collection_title(None, &["Crisp Swift".to_string()]),
            "Crisp Swift"
        );
        assert_eq!(
            format_pane_collection_title(
                None,
                &["Crisp Swift".to_string(), "diff · app".to_string()]
            ),
            "Crisp Swift + diff · app"
        );
        assert_eq!(
            format_pane_collection_title(None, &["shell".to_string(), "shell".to_string()]),
            "shell ×2"
        );
        assert_eq!(
            format_pane_collection_title(
                None,
                &[
                    "Crisp Swift".to_string(),
                    "diff".to_string(),
                    "code editor".to_string()
                ]
            ),
            "Crisp Swift + 2 more"
        );
    }
}
