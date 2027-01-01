use crate::actions::{PaletteNextFilter, PalettePrevFilter, shortcut_display_for};
use crate::file_preview_pane::language_icon_and_color;
use crate::motion::{modal_spring, spring_f32};
use crate::shell::{RecentlyClosedItem, ShellView};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, ThemeSource, ThemeTokens, active_design_schema_id,
    all_available_themes, modal_shadows, px, rgb_hex, theme_pack_by_id,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, relative,
};
use std::fs;
use std::path::{Path, PathBuf};
use term_core::{
    AgentBackdropStyle, AgentInterfaceMode, AgentKind, AppearanceMode, Direction, EditorKeymap,
    LayoutMode, OmpSessionSummary, RailSide, TabId, WindowMaterial, format_relative_time,
    list_emu_sessions, list_omp_sessions, now_unix_ms, resolve_agent_binary,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaletteFilter {
    #[default]
    All,
    Panes,
    History,
    Files,
    Commands,
    Layouts,
    Themes,
}

impl PaletteFilter {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::Panes,
        Self::History,
        Self::Files,
        Self::Commands,
        Self::Layouts,
        Self::Themes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Panes => "Panes",
            Self::History => "History",
            Self::Files => "Files",
            Self::Commands => "Commands",
            Self::Layouts => "Layouts",
            Self::Themes => "Themes",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSection {
    Panes,
    RecentlyClosed,
    History,
    Actions,
    Files,
    Layouts,
    Schemas,
    Themes,
}

impl PaletteSection {
    pub fn heading(self) -> &'static str {
        match self {
            Self::Panes => "Panes",
            Self::RecentlyClosed => "Recently closed",
            Self::History => "Session history",
            Self::Actions => "Commands",
            Self::Files => "Files",
            Self::Layouts => "Layouts",
            Self::Schemas => "Design presets",
            Self::Themes => "Color schemes",
        }
    }
}

#[derive(Clone)]
pub enum PaletteIcon {
    Glyph(IconName),
    File { name: String },
    Swatches([Hsla; 4]),
    Rewind,
}

#[derive(Clone)]
pub enum PaletteAction {
    SetLayout(LayoutMode),
    ToggleRailSide,
    ToggleRail,
    ApplyDesignSchema(&'static str),
    ApplyTheme(String),
    SetAgentBackdrop(AgentBackdropStyle),
    OpenFile(PathBuf),
    SaveFile,
    OpenAgent,
    OpenAgentHistory,
    ToggleFoldWork,
    CustomizeAgentView,
    ResumeAgentSession { cwd: PathBuf, session_id: String },
    OpenAgentKind(AgentKind),
    OpenBrowser,
    OpenBrowserPip,
    PopOutPaneToPip,
    ToggleSecretsVault,
    ToggleMemory,
    ToggleAgentInterface,
    ToggleAutomations,
    OpenSkillsMarketplace,
    OpenMcpMarketplace,
    ToggleUsageInsights,
    SetEditorKeymap(EditorKeymap),
    NewTab,
    RenameTab,
    ChangeFolder,
    SplitRight,
    SplitDown,
    MovePane(Direction),
    RebalancePanes,
    ToggleMaximize,
    ToggleGit,
    ToggleFiles,
    ToggleFind,
    ToggleNotifications,
    JumpToLatestNotification,
    ToggleDoNotDisturb,
    ConfigureAgentHooks,
    SendTestNotification,
    OpenSettings,
    CheckForUpdates,
    SelectTab(TabId),
    ReopenClosed(RecentlyClosedItem),
}

#[derive(Clone)]
pub struct PaletteItem {
    pub section: PaletteSection,
    pub label: String,
    pub detail: String,
    pub icon: PaletteIcon,
    pub shortcut: Option<String>,
    pub is_active: bool,
    pub action: PaletteAction,
}

pub struct CommandPaletteState {
    pub input: Entity<InputState>,
    pub query: String,
    pub filter: PaletteFilter,
    pub selected: usize,
    pub scroll: ScrollHandle,
    pub cached_files: Vec<PathBuf>,
    pub cached_sessions: Vec<OmpSessionSummary>,
    _input_sub: Subscription,
}

impl CommandPaletteState {
    pub fn new(window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Run a command or go to a pane...")
        });
        let sub = cx.subscribe(&input, |shell, input_entity, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                let next = input_entity.read(cx).value().to_string();
                if shell.command_palette.query != next {
                    shell.command_palette.query = next;
                    shell.command_palette.selected = 0;
                    shell.command_palette.scroll.scroll_to_item(0);
                    shell.sync_palette_theme_preview(cx);
                    cx.notify();
                }
            }
        });
        Self {
            input,
            query: String::new(),
            filter: PaletteFilter::All,
            selected: 0,
            scroll: ScrollHandle::new(),
            cached_files: Vec::new(),
            cached_sessions: Vec::new(),
            _input_sub: sub,
        }
    }

    pub fn prepare_open(
        &mut self,
        root_dir: &Path,
        show_hidden: bool,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.prepare_open_with_filter(root_dir, show_hidden, PaletteFilter::All, window, cx);
    }

    pub fn prepare_open_with_filter(
        &mut self,
        root_dir: &Path,
        show_hidden: bool,
        filter: PaletteFilter,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.query.clear();
        self.filter = filter;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        self.cached_files = collect_workspace_files(root_dir, show_hidden, 4, 240);
        let emu_override = cx.global::<AppThemeState>().settings.agent_emu_binary.clone();
        let bg_sessions = cx.background_executor().spawn(async move {
            let mut merged = list_emu_sessions(emu_override.as_deref(), None, 80);
            merged.extend(list_omp_sessions(None, false, 80));
            merged.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
            merged.truncate(120);
            merged
        });
        cx.spawn(async move |this, cx| {
            let loaded = bg_sessions.await;
            let _ = this.update(cx, |shell, cx| {
                shell.command_palette.cached_sessions = loaded;
                cx.notify();
            });
        })
        .detach();
        self.input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    pub fn open_with_query(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.query = query.to_string();
        self.filter = if query.trim().to_ascii_lowercase().starts_with("theme:") {
            PaletteFilter::Themes
        } else {
            PaletteFilter::All
        };
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        let q = self.query.clone();
        self.input.update(cx, |inp, cx| {
            inp.set_value(q, window, cx);
        });
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<ShellView>) {
        self.query.clear();
        self.selected = 0;
        self.input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
    }

    pub fn set_filter(&mut self, filter: PaletteFilter) {
        self.filter = filter;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }
}

fn shorten_home(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(home) = dirs::home_dir() {
        let hs = home.display().to_string();
        if raw == hs {
            return "~".to_string();
        }
        if let Some(rest) = raw.strip_prefix(&hs)
            && rest.starts_with('/')
        {
            return format!("~{rest}");
        }
    }
    raw
}

fn collect_workspace_files(
    root: &Path,
    show_hidden: bool,
    max_depth: usize,
    limit: usize,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut kids: Vec<(bool, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == "target" || name == "node_modules" || name == "dist" {
                continue;
            }
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            kids.push((is_dir, path));
        }
        kids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (is_dir, path) in kids {
            if is_dir {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else {
                out.push(path);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out
}

fn match_score(query: &str, label: &str, detail: &str, section: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let lbl = label.to_lowercase();
    let det = detail.to_lowercase();
    let sec = section.to_lowercase();
    let hay = format!("{lbl} {det} {sec}");
    let mut score = 0i32;
    for tok in q.split_whitespace() {
        if lbl == tok {
            score += 120;
        } else if lbl.starts_with(tok) {
            score += 80;
        } else if lbl.contains(&format!(" {tok}"))
            || lbl.contains(&format!("/{tok}"))
            || lbl.contains(&format!("-{tok}"))
        {
            score += 56;
        } else if lbl.contains(tok) {
            score += 36;
        } else if hay.contains(tok) {
            score += 14;
        } else {
            return None;
        }
    }
    Some(score)
}

pub fn highlighted_theme_id(shell: &ShellView, cx: &Context<ShellView>) -> Option<String> {
    let items = build_palette_items(shell, cx);
    if items.is_empty() {
        return None;
    }
    let sel = shell.command_palette.selected.min(items.len() - 1);
    match &items[sel].action {
        PaletteAction::ApplyTheme(id) => Some(id.clone()),
        _ => None,
    }
}

pub fn build_palette_items(shell: &ShellView, cx: &Context<ShellView>) -> Vec<PaletteItem> {
    let app_theme = cx.global::<AppThemeState>();
    let settings = &app_theme.settings;
    let is_dark = app_theme.tokens.is_dark;
    let active_layout = settings.layout;
    let active_schema = active_design_schema_id(settings);
    let active_theme = settings.active_theme_id(is_dark);
    let active_backdrop = settings.agent_backdrop_style;
    let active_tab_id = shell.workspace.active_tab_id;
    let filter = shell.command_palette.filter;
    let query = shell.command_palette.query.as_str();
    let has_query = !query.trim().is_empty();
    let has_active_editor = shell.focused_is_editable_file();

    let mut all: Vec<(i32, usize, PaletteItem)> = Vec::new();
    let mut seq = 0usize;
    let mut push = |item: PaletteItem| -> bool {
        if let Some(score) = match_score(query, &item.label, &item.detail, item.section.heading()) {
            all.push((score, seq, item));
            seq += 1;
            true
        } else {
            false
        }
    };

    // 1. Open panes / tabs (matches reference: Panes at the top with ⌘1, ⌘2...)
    if matches!(filter, PaletteFilter::All | PaletteFilter::Panes) {
        for (idx, tab) in shell.workspace.tabs.iter().enumerate() {
            let is_current = tab.id == active_tab_id;
            let detail = if is_current {
                format!("{} · current", tab.subtitle())
            } else {
                tab.subtitle()
            };
            let icon = tab
                .panes
                .get(&tab.focused_pane)
                .map(|p| match &p.kind {
                    term_core::PaneKind::FilePreview { path } => PaletteIcon::File {
                        name: path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("")
                            .to_string(),
                    },
                    term_core::PaneKind::Terminal => PaletteIcon::Glyph(IconName::Terminal),
                    term_core::PaneKind::Settings => PaletteIcon::Glyph(IconName::Settings),
                    term_core::PaneKind::UsageInsights => {
                        PaletteIcon::Glyph(IconName::ChartSpline)
                    }
                    term_core::PaneKind::Automations => PaletteIcon::Glyph(IconName::Workflow),
                    term_core::PaneKind::Agent { .. } => PaletteIcon::Glyph(IconName::Sparkles),
                    term_core::PaneKind::Browser { .. } => PaletteIcon::Glyph(IconName::Globe),
                    term_core::PaneKind::SecretsVault => PaletteIcon::Glyph(IconName::ShieldCheck),
                    term_core::PaneKind::Memory => PaletteIcon::Glyph(IconName::Brain),
                    term_core::PaneKind::DiffReview { .. } => {
                        PaletteIcon::Glyph(IconName::FileDiff)
                    }
                })
                .unwrap_or(PaletteIcon::Glyph(IconName::Terminal));
            push(PaletteItem {
                section: PaletteSection::Panes,
                label: tab.display_title(),
                detail,
                icon,
                shortcut: (idx < 9).then(|| format!("⌘{}", idx + 1)),
                is_active: is_current,
                action: PaletteAction::SelectTab(tab.id),
            });
        }
    }

    // 2. Recently closed tabs/panes (clean rewind icon + shortened ~ path)
    if matches!(filter, PaletteFilter::All | PaletteFilter::Panes) {
        for item in &shell.recently_closed {
            let detail = shorten_home(&item.path);
            push(PaletteItem {
                section: PaletteSection::RecentlyClosed,
                label: item.title.clone(),
                detail,
                icon: PaletteIcon::Rewind,
                shortcut: None,
                is_active: false,
                action: PaletteAction::ReopenClosed(item.clone()),
            });
        }
    }

    // 2b. Saved agent session history
    if filter == PaletteFilter::History || (filter == PaletteFilter::All && has_query) {
        let now_ms = now_unix_ms();
        let hist_limit = if filter == PaletteFilter::History {
            48
        } else {
            12
        };
        for s in shell.command_palette.cached_sessions.iter().take(hist_limit) {
            let rel = format_relative_time(s.updated_at_ms, now_ms);
            let turns = if s.user_turns == 1 {
                "1 turn".to_string()
            } else {
                format!("{} turns", s.user_turns)
            };
            push(PaletteItem {
                section: PaletteSection::History,
                label: s.display_title(),
                detail: format!("{} · {} · {}", s.workspace_label(), turns, rel),
                icon: PaletteIcon::Glyph(IconName::Clock),
                shortcut: None,
                is_active: false,
                action: PaletteAction::ResumeAgentSession {
                    cwd: s.cwd.clone(),
                    session_id: s.session_id.clone(),
                },
            });
        }
    }

    // 3. Commands / Actions
    let sc = |id: &str| shortcut_display_for(id, &settings.keybinding_overrides);
    if matches!(filter, PaletteFilter::All | PaletteFilter::Commands) {
        let mut actions = Vec::new();
        if has_active_editor {
            actions.push(PaletteItem {
                section: PaletteSection::Actions,
                label: "Save active file".into(),
                detail: "Write changes to disk".into(),
                icon: PaletteIcon::Glyph(IconName::Save),
                shortcut: sc("save_file"),
                is_active: false,
                action: PaletteAction::SaveFile,
            });
        }
        let default_agent = settings.agent_default_kind;
        actions.extend([
            PaletteItem {
                section: PaletteSection::Actions,
                label: match settings.agent_interface_mode {
                    AgentInterfaceMode::AcpFrontend => {
                        format!("Open {} (Visual Agent)", default_agent.display_name())
                    }
                    AgentInterfaceMode::CliTerminal => {
                        format!("Open {} (CLI Terminal)", default_agent.display_name())
                    }
                },
                detail: "default coding agent".into(),
                icon: PaletteIcon::Glyph(IconName::Sparkles),
                shortcut: sc("open_agent"),
                is_active: false,
                action: PaletteAction::OpenAgent,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Agent Session History".into(),
                detail: "browse & resume saved OMP sessions".into(),
                icon: PaletteIcon::Glyph(IconName::Clock),
                shortcut: sc("open_agent_history"),
                is_active: false,
                action: PaletteAction::OpenAgentHistory,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: if settings.agent_fold_work {
                    "Agent: Disable Fold Work".into()
                } else {
                    "Agent: Enable Fold Work".into()
                },
                detail: "collapse completed tool calls into compact work groups".into(),
                icon: PaletteIcon::Glyph(IconName::Layers),
                shortcut: sc("toggle_fold_work"),
                is_active: settings.agent_fold_work,
                action: PaletteAction::ToggleFoldWork,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Customize Agent View".into(),
                detail: "style presets, folding, tools, typography & chrome".into(),
                icon: PaletteIcon::Glyph(IconName::SlidersHorizontal),
                shortcut: None,
                is_active: false,
                action: PaletteAction::CustomizeAgentView,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: format!(
                    "Toggle Agent Interface → {}",
                    settings.agent_interface_mode.toggle().label()
                ),
                detail: format!("currently {}", settings.agent_interface_mode.label()),
                icon: PaletteIcon::Glyph(IconName::Plug),
                shortcut: sc("toggle_agent_interface"),
                is_active: false,
                action: PaletteAction::ToggleAgentInterface,
            },
        ]);
        for &kind in AgentKind::ALL {
            let ready =
                resolve_agent_binary(kind, settings.agent_binary_override(kind)).is_some();
            actions.push(PaletteItem {
                section: PaletteSection::Actions,
                label: format!("Open {} Agent", kind.display_name()),
                detail: if ready {
                    format!("{} · `{}` ready", kind.protocol_label(), kind.cli_binary_name())
                } else {
                    format!("{} · `{}` not found", kind.protocol_label(), kind.cli_binary_name())
                },
                icon: PaletteIcon::Glyph(IconName::Sparkles),
                shortcut: None,
                is_active: kind == default_agent,
                action: PaletteAction::OpenAgentKind(kind),
            });
        }
        actions.extend([
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Open Built-in Browser".into(),
                detail: "native WebView pane controlled by you or coding agents".into(),
                icon: PaletteIcon::Glyph(IconName::Globe),
                shortcut: sc("open_browser"),
                is_active: false,
                action: PaletteAction::OpenBrowser,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Open Browser in Picture-in-Picture".into(),
                detail: "floating bottom-right overlay browser window".into(),
                icon: PaletteIcon::Glyph(IconName::PictureInPicture2),
                shortcut: None,
                is_active: false,
                action: PaletteAction::OpenBrowserPip,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Float Pane on Top (Picture-in-Picture)".into(),
                detail: "pop active pane into bottom-right overlay window".into(),
                icon: PaletteIcon::Glyph(IconName::PictureInPicture2),
                shortcut: sc("pop_out_pip"),
                is_active: false,
                action: PaletteAction::PopOutPaneToPip,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Secrets Vault".into(),
                detail: "encrypted passwords, API keys & browser autofill".into(),
                icon: PaletteIcon::Glyph(IconName::ShieldCheck),
                shortcut: sc("secrets_vault"),
                is_active: false,
                action: PaletteAction::ToggleSecretsVault,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Shared OMP Memory".into(),
                detail: "persistent workspace memory synced across OMP, Claude, Codex, Pi & Antigravity".into(),
                icon: PaletteIcon::Glyph(IconName::Brain),
                shortcut: sc("shared_memory"),
                is_active: false,
                action: PaletteAction::ToggleMemory,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Automations & Workflows".into(),
                detail: "scheduled & GitHub/Slack/Linear/Sentry agent canvas + calendar".into(),
                icon: PaletteIcon::Glyph(IconName::Workflow),
                shortcut: sc("automations"),
                is_active: shell.is_automations_open(),
                action: PaletteAction::ToggleAutomations,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Open Skills Marketplace".into(),
                detail: "browse & install skills.sh skills for OMP".into(),
                icon: PaletteIcon::Glyph(IconName::Sparkles),
                shortcut: sc("skills_marketplace"),
                is_active: shell.is_skills_marketplace_open(),
                action: PaletteAction::OpenSkillsMarketplace,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Open MCP Marketplace".into(),
                detail: "browse & install MCP servers for OMP".into(),
                icon: PaletteIcon::Glyph(IconName::Plug),
                shortcut: sc("mcp_marketplace"),
                is_active: shell.is_mcp_marketplace_open(),
                action: PaletteAction::OpenMcpMarketplace,
            },


            PaletteItem {
                section: PaletteSection::Actions,
                label: "OMP Usage Insights".into(),
                detail: "tokens, cache hit rate & spend by model".into(),
                icon: PaletteIcon::Glyph(IconName::ChartSpline),
                shortcut: sc("usage_insights"),
                is_active: shell.is_usage_insights_open(),
                action: PaletteAction::ToggleUsageInsights,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "New terminal tab".into(),
                detail: "current directory".into(),
                icon: PaletteIcon::Glyph(IconName::Plus),
                shortcut: sc("new_tab"),
                is_active: false,
                action: PaletteAction::NewTab,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Rename active tab".into(),
                detail: "custom label".into(),
                icon: PaletteIcon::Glyph(IconName::Pencil),
                shortcut: sc("rename_tab"),
                is_active: false,
                action: PaletteAction::RenameTab,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Change workspace base folder…".into(),
                detail: "move tab & shell cwd".into(),
                icon: PaletteIcon::Glyph(IconName::FolderOpen),
                shortcut: sc("change_folder"),
                is_active: false,
                action: PaletteAction::ChangeFolder,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Toggle Git & Changes".into(),
                detail: if shell.companion_open {
                    "open".into()
                } else {
                    "sidebar".into()
                },
                icon: PaletteIcon::Glyph(IconName::GitBranch),
                shortcut: sc("toggle_git"),
                is_active: shell.companion_open,
                action: PaletteAction::ToggleGit,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Toggle File Explorer".into(),
                detail: if shell.files_open { "open".into() } else { "sidebar".into() },
                icon: PaletteIcon::Glyph(IconName::PanelLeft),
                shortcut: sc("toggle_files"),
                is_active: shell.files_open,
                action: PaletteAction::ToggleFiles,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Split pane right".into(),
                detail: "horizontal".into(),
                icon: PaletteIcon::Glyph(IconName::Columns2),
                shortcut: sc("split_right"),
                is_active: false,
                action: PaletteAction::SplitRight,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Split pane down".into(),
                detail: "vertical".into(),
                icon: PaletteIcon::Glyph(IconName::Rows2),
                shortcut: sc("split_down"),
                is_active: false,
                action: PaletteAction::SplitDown,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Maximize or restore pane".into(),
                detail: "zoom".into(),
                icon: PaletteIcon::Glyph(IconName::Maximize2),
                shortcut: sc("toggle_maximize"),
                is_active: false,
                action: PaletteAction::ToggleMaximize,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Rebalance split panes".into(),
                detail: "equalize".into(),
                icon: PaletteIcon::Glyph(IconName::LayoutGrid),
                shortcut: sc("rebalance_panes"),
                is_active: false,
                action: PaletteAction::RebalancePanes,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Find in terminal or editor".into(),
                detail: "scrollback / code".into(),
                icon: PaletteIcon::Glyph(IconName::Search),
                shortcut: sc("toggle_find"),
                is_active: false,
                action: PaletteAction::ToggleFind,
            },
        ]);
        for &km in EditorKeymap::ALL {
            actions.push(PaletteItem {
                section: PaletteSection::Actions,
                label: format!("Editor bindings: {}", km.label()),
                detail: if settings.editor_keymap == km {
                    "active".into()
                } else {
                    "code editor keymap".into()
                },
                icon: PaletteIcon::Glyph(IconName::Keyboard),
                shortcut: None,
                is_active: settings.editor_keymap == km,
                action: PaletteAction::SetEditorKeymap(km),
            });
        }
        actions.extend([
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Notification Center".into(),
                detail: {
                    let unread = shell.notifications.unread_count();
                    if unread > 0 {
                        format!("{unread} unread")
                    } else {
                        "agent alerts".into()
                    }
                },
                icon: PaletteIcon::Glyph(if shell.notifications.unread_count() > 0 {
                    IconName::BellDot
                } else {
                    IconName::Bell
                }),
                shortcut: sc("notifications"),
                is_active: false,
                action: PaletteAction::ToggleNotifications,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Jump to latest unread alert".into(),
                detail: "focus pane".into(),
                icon: PaletteIcon::Glyph(IconName::BellRing),
                shortcut: sc("jump_latest_alert"),
                is_active: false,
                action: PaletteAction::JumpToLatestNotification,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: if settings.notifications.do_not_disturb {
                    "Disable Do Not Disturb".into()
                } else {
                    "Enable Do Not Disturb".into()
                },
                detail: "mute notifications".into(),
                icon: PaletteIcon::Glyph(if settings.notifications.do_not_disturb {
                    IconName::Bell
                } else {
                    IconName::BellOff
                }),
                shortcut: None,
                is_active: settings.notifications.do_not_disturb,
                action: PaletteAction::ToggleDoNotDisturb,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Configure agent notification hooks".into(),
                detail: "Antigravity, Claude, Codex, Gemini".into(),
                icon: PaletteIcon::Glyph(IconName::Plug),
                shortcut: None,
                is_active: false,
                action: PaletteAction::ConfigureAgentHooks,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Send test agent notification".into(),
                detail: "preview toast & sound".into(),
                icon: PaletteIcon::Glyph(IconName::Bot),
                shortcut: None,
                is_active: false,
                action: PaletteAction::SendTestNotification,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Settings".into(),
                detail: "appearance & tuning".into(),
                icon: PaletteIcon::Glyph(IconName::Settings),
                shortcut: sc("toggle_settings"),
                is_active: false,
                action: PaletteAction::OpenSettings,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Check for updates".into(),
                detail: "GitHub Releases".into(),
                icon: PaletteIcon::Glyph(IconName::RefreshCw),
                shortcut: None,
                is_active: false,
                action: PaletteAction::CheckForUpdates,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane left".into(),
                detail: "swap".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowLeft),
                shortcut: sc("move_left"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Left),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane right".into(),
                detail: "swap".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowRight),
                shortcut: sc("move_right"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Right),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane up".into(),
                detail: "swap".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowUp),
                shortcut: sc("move_up"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Up),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane down".into(),
                detail: "swap".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowDown),
                shortcut: sc("move_down"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Down),
            },
        ]);
        let limit = if filter == PaletteFilter::Commands || has_query {
            actions.len()
        } else {
            6
        };
        for item in actions.into_iter().take(limit) {
            push(item);
        }
    }

    // 4. Files
    if matches!(filter, PaletteFilter::All | PaletteFilter::Files) {
        let file_limit = if filter == PaletteFilter::Files || has_query {
            40
        } else {
            5
        };
        let mut added = 0usize;
        for path in &shell.command_palette.cached_files {
            if !has_query && added >= file_limit {
                break;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let rel = path
                .parent()
                .and_then(|p| p.strip_prefix(&shell.files.root_dir).ok())
                .map(|r| {
                    let s = r.to_string_lossy();
                    if s.is_empty() {
                        shell
                            .files
                            .root_dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("workspace")
                            .to_string()
                    } else {
                        s.into_owned()
                    }
                })
                .unwrap_or_default();
            if push(PaletteItem {
                section: PaletteSection::Files,
                label: name.clone(),
                detail: rel,
                icon: PaletteIcon::File { name },
                shortcut: None,
                is_active: false,
                action: PaletteAction::OpenFile(path.clone()),
            }) {
                added += 1;
            }
        }
    }

    // 5. Layouts
    if matches!(filter, PaletteFilter::All | PaletteFilter::Layouts) {
        let rail_side = cx.global::<AppThemeState>().settings.rail_side;
        let layouts = [
            (
                LayoutMode::Rail,
                "Rail",
                if rail_side == RailSide::Right {
                    "right sidebar"
                } else {
                    "left sidebar"
                },
                if rail_side == RailSide::Right {
                    IconName::PanelRight
                } else {
                    IconName::PanelLeft
                },
            ),
            (LayoutMode::Float, "Float", "floating glass pill", IconName::PanelTop),
            (LayoutMode::Studio, "Studio", "top tab bar", IconName::AppWindow),
            (LayoutMode::Dock, "Dock", "bottom taskbar", IconName::PanelBottom),
            (LayoutMode::Focus, "Focus", "26px tmux statusline", IconName::Minus),
        ];
        for (mode, name, detail, icon) in layouts {
            let is_cur = mode == active_layout;
            push(PaletteItem {
                section: PaletteSection::Layouts,
                label: name.into(),
                detail: if is_cur {
                    format!("{detail} · current")
                } else {
                    detail.into()
                },
                icon: PaletteIcon::Glyph(icon),
                shortcut: sc("cycle_layout"),
                is_active: is_cur,
                action: PaletteAction::SetLayout(mode),
            });
        }
        push(PaletteItem {
            section: PaletteSection::Layouts,
            label: if settings.rail_collapsed {
                "Show Rail sidebar".into()
            } else {
                "Hide Rail sidebar".into()
            },
            detail: "rail visibility".into(),
            icon: PaletteIcon::Glyph(IconName::PanelLeft),
            shortcut: sc("toggle_rail"),
            is_active: !settings.rail_collapsed,
            action: PaletteAction::ToggleRail,
        });
        push(PaletteItem {
            section: PaletteSection::Layouts,
            label: if rail_side == RailSide::Left {
                "Move Rail to right".into()
            } else {
                "Move Rail to left".into()
            },
            detail: "rail position".into(),
            icon: PaletteIcon::Glyph(if rail_side == RailSide::Left {
                IconName::PanelRight
            } else {
                IconName::PanelLeft
            }),
            shortcut: None,
            is_active: false,
            action: PaletteAction::ToggleRailSide,
        });
    }

    // 6. Design schemas & Color schemes
    if matches!(filter, PaletteFilter::All | PaletteFilter::Themes) {
        let schema_limit = if filter == PaletteFilter::Themes || has_query {
            DESIGN_SCHEMAS.len()
        } else {
            0
        };
        for schema in DESIGN_SCHEMAS.iter().take(schema_limit) {
            let pack = theme_pack_by_id(schema.theme_id);
            let is_cur = active_schema == Some(schema.id);
            push(PaletteItem {
                section: PaletteSection::Schemas,
                label: schema.name.into(),
                detail: if is_cur {
                    "preset · current".into()
                } else {
                    schema.tagline.into()
                },
                icon: PaletteIcon::Swatches([
                    rgb_hex(pack.term_bg),
                    rgb_hex(pack.term_fg),
                    rgb_hex(pack.accent_rgb()),
                    rgb_hex(pack.ansi[2]),
                ]),
                shortcut: None,
                is_active: is_cur,
                action: PaletteAction::ApplyDesignSchema(schema.id),
            });
        }
        let available_themes = all_available_themes();
        let theme_limit = if filter == PaletteFilter::Themes || has_query {
            available_themes.len()
        } else {
            4
        };
        for pack in available_themes.into_iter().take(theme_limit) {
            let is_cur = pack.id.eq_ignore_ascii_case(active_theme);
            let source_label = match pack.source {
                ThemeSource::BuiltIn => {
                    if matches!(pack.appearance, AppearanceMode::Light) {
                        "Light"
                    } else {
                        "Dark"
                    }
                }
                ThemeSource::CustomJson => "Custom JSON",
                ThemeSource::Omp => "OMP theme",
                ThemeSource::Imported => "Imported",
            };
            push(PaletteItem {
                section: PaletteSection::Themes,
                label: format!("Theme: {}", pack.name),
                detail: if is_cur {
                    format!("{source_label} · current")
                } else {
                    source_label.to_string()
                },
                icon: PaletteIcon::Swatches([
                    rgb_hex(pack.term_bg),
                    rgb_hex(pack.term_fg),
                    rgb_hex(pack.accent_rgb),
                    rgb_hex(pack.ansi[2]),
                ]),
                shortcut: None,
                is_active: is_cur,
                action: PaletteAction::ApplyTheme(pack.id),
            });
        }
        if filter == PaletteFilter::Themes || has_query {
            let cur_pack = theme_pack_by_id(active_theme);
            for &style in AgentBackdropStyle::ALL {
                let is_cur = style == active_backdrop;
                push(PaletteItem {
                    section: PaletteSection::Themes,
                    label: format!("Agent Backdrop: {}", style.label()),
                    detail: if is_cur {
                        "agent gradient · current".into()
                    } else {
                        "agent gradient".into()
                    },
                    icon: PaletteIcon::Swatches([
                        rgb_hex(cur_pack.term_bg),
                        rgb_hex(cur_pack.term_fg),
                        rgb_hex(cur_pack.accent_rgb()),
                        rgb_hex(cur_pack.ansi[2]),
                    ]),
                    shortcut: None,
                    is_active: is_cur,
                    action: PaletteAction::SetAgentBackdrop(style),
                });
            }
        }
    }

    if has_query {
        all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    let cap = if filter == PaletteFilter::Themes || has_query {
        96
    } else if filter == PaletteFilter::All {
        36
    } else {
        48
    };
    all.into_iter().take(cap).map(|(_, _, item)| item).collect()
}

/// Maps a logical selected item index to its visual child index in the scrollable
/// column (accounting for inserted section headers when browsing unfiltered).
pub fn visual_index_for_selection(items: &[PaletteItem], selected: usize, grouped: bool) -> usize {
    if !grouped {
        return selected;
    }
    let mut visual = 0usize;
    let mut last_sec: Option<PaletteSection> = None;
    for (idx, item) in items.iter().enumerate() {
        if last_sec != Some(item.section) {
            last_sec = Some(item.section);
            visual += 1;
        }
        if idx == selected {
            return visual;
        }
        visual += 1;
    }
    0
}

fn mini_kbd(key: &'static str, is_dark: bool, tokens: &ThemeTokens) -> AnyElement {
    let cap_bg = if is_dark {
        Hsla::white().opacity(0.065)
    } else {
        Hsla::black().opacity(0.055)
    };
    let cap_border = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.10)
    };
    div()
        .h(px(21.0))
        .min_w(px(21.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(cap_bg)
        .border_1()
        .border_color(cap_border)
        .flex()
        .items_center()
        .justify_center()
        .font_family(tokens.ui_sans.clone())
        .text_size(px(11.0))
        .text_color(tokens.text_muted)
        .child(key)
        .into_any_element()
}

fn row_kbd(key: String, is_dark: bool, tokens: &ThemeTokens) -> AnyElement {
    let cap_bg = if is_dark {
        Hsla::white().opacity(0.075)
    } else {
        Hsla::black().opacity(0.055)
    };
    let cap_border = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.10)
    };
    div()
        .h(px(22.0))
        .min_w(px(26.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(cap_bg)
        .border_1()
        .border_color(cap_border)
        .flex()
        .items_center()
        .justify_center()
        .font_family(tokens.ui_sans.clone())
        .text_size(px(11.0))
        .text_color(tokens.text_muted)
        .child(key)
        .into_any_element()
}

pub fn render_command_palette(
    shell: &ShellView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let open_t = spring_f32(
        "cmd-palette-open-t",
        if open { 1.0 } else { 0.0 },
        modal_spring(),
        window,
        cx,
    );
    if !open && open_t <= 0.015 {
        return None;
    }
    let t = open_t.clamp(0.0, 1.0);
    let settings = &cx.global::<AppThemeState>().settings;
    let is_dock = settings.layout == LayoutMode::Dock;
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let is_dark = tokens.is_dark;
    let kt = cx.theme().clone();

    let card_bg = tokens
        .surface_dialog
        .opacity(if is_solid { 1.0 } else { 0.94 });
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.12)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.075)
    } else {
        Hsla::black().opacity(0.08)
    };
    let sel_bg = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.065)
    };
    let sel_rim = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.07)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.045)
    } else {
        Hsla::black().opacity(0.035)
    };
    let active_pill_accent = tokens.accent;

    let items = build_palette_items(shell, cx);
    let total = items.len();
    let sel = if total == 0 {
        0
    } else {
        shell.command_palette.selected.min(total - 1)
    };
    let grouped = shell.command_palette.filter == PaletteFilter::All
        && shell.command_palette.query.trim().is_empty();
    let filter_active = shell.command_palette.filter;

    let mut rows: Vec<AnyElement> = Vec::new();
    if items.is_empty() {
        rows.push(
            div()
                .w_full()
                .py(px(40.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Search)
                        .size(px(18.0))
                        .text_color(tokens.text_faint.opacity(0.65)),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child("No matches found"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_faint)
                        .child("Try another term or press tab to switch categories"),
                )
                .into_any_element(),
        );
    } else {
        let mut last_sec: Option<PaletteSection> = None;
        for (idx, item) in items.into_iter().enumerate() {
            if grouped && last_sec != Some(item.section) {
                let first_group = last_sec.is_none();
                last_sec = Some(item.section);
                rows.push(
                    div()
                        .w_full()
                        .pt(px(if first_group { 4.0 } else { 14.0 }))
                        .pb(px(5.0))
                        .px(px(12.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted.opacity(0.88))
                        .child(item.section.heading())
                        .into_any_element(),
                );
            }
            let is_sel = idx == sel;
            let action = item.action.clone();
            let preview_theme_id = match &item.action {
                PaletteAction::ApplyTheme(id) => Some(id.clone()),
                _ => None,
            };
            let icon_el = render_palette_icon(&item.icon, item.is_active, is_sel, &tokens, &kt);

            rows.push(
                div()
                    .id(SharedString::from(format!("pal-item-{idx}")))
                    .w_full()
                    .h(px(40.0))
                    .px(px(11.0))
                    .rounded(px(9.0))
                    .when(is_sel, |d| {
                        d.bg(sel_bg).border_1().border_color(sel_rim)
                    })
                    .when(!is_sel, |d| {
                        d.border_1()
                            .border_color(gpui_kit::transparent_black())
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .when_some(preview_theme_id, |d, pid| {
                        d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.set_preview_theme_id(Some(pid.clone()), cx);
                            } else {
                                this.end_palette_theme_hover(&pid, cx);
                            }
                        }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_palette_action(action.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(11.0))
                            .child(icon_el)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_none()
                                            .max_w(px(340.0))
                                            .truncate()
                                            .text_size(px(13.5))
                                            .font_weight(if is_sel {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if is_sel {
                                                tokens.text
                                            } else {
                                                tokens.text.opacity(0.88)
                                            })
                                            .child(item.label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .text_color(tokens.text_faint)
                                            .child(item.detail),
                                    ),
                            ),
                    )
                    .when_some(item.shortcut, |d, sc| d.child(row_kbd(sc, is_dark, &tokens)))
                    .into_any_element(),
            );
        }
    }

    // Minimal filter tabs matching reference (accent-ringed pill for active, bare text for rest).
    let filter_bar = div()
        .h(px(46.0))
        .px(px(16.0))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0))
        .children(PaletteFilter::ALL.iter().map(|&f| {
            let active = f == filter_active;
            div()
                .id(SharedString::from(format!("pal-flt-{}", f.label())))
                .h(px(28.0))
                .px(px(if active { 12.0 } else { 10.0 }))
                .rounded_full()
                .when(active, |d| {
                    d.bg(active_pill_accent.opacity(0.14))
                        .border_1()
                        .border_color(active_pill_accent.opacity(0.58))
                })
                .when(!active, |d| {
                    d.border_1()
                        .border_color(gpui_kit::transparent_black())
                        .hover(move |s| s.bg(hover_bg))
                })
                .flex()
                .items_center()
                .text_size(px(13.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    active_pill_accent
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.command_palette.set_filter(f);
                    this.sync_palette_theme_preview(cx);
                    window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                    cx.notify();
                }))
                .child(f.label())
        }));

    Some(
        div()
            .id("palette-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(px(if is_dock { 46.0 } else { 0.0 }))
            .overflow_hidden()
            .bg(Hsla::black().opacity((if is_dock { 0.24 } else { 0.34 }) * t))
            .when(is_dock, |d| d.pb(px(14.0)).items_end())
            .when(!is_dock, |d| d.pt(px(86.0 - 14.0 * (1.0 - t))).items_start())
            .flex()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(
                div()
                    .id("palette-card")
                    .key_context("CommandPalette")
                    .relative()
                    .when(is_dock, |d| d.top(px((1.0 - t) * 76.0)))
                    .w(px(660.0))
                    .max_w(relative(0.92))
                    .max_h(px(540.0))
                    .rounded(px(18.0))
                    .opacity(t)
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(modal_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_action(cx.listener(|this, _: &PaletteNextFilter, window, cx| {
                        let next = this.command_palette.filter.next();
                        this.command_palette.set_filter(next);
                        this.sync_palette_theme_preview(cx);
                        window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &PalettePrevFilter, window, cx| {
                        let prev = this.command_palette.filter.prev();
                        this.command_palette.set_filter(prev);
                        this.sync_palette_theme_preview(cx);
                        window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Generous airy search bar
                    .child(
                        div()
                            .h(px(58.0))
                            .px(px(20.0))
                            .flex_none()
                            .border_b_1()
                            .border_color(hairline)
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(17.0))
                                    .flex_none()
                                    .text_color(tokens.text_muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        Input::new(&shell.command_palette.input)
                                            .appearance(false)
                                            .bordered(false)
                                            .cleanable(true)
                                            .text_size(px(16.0)),
                                    ),
                            )
                            .child(mini_kbd("esc", is_dark, &tokens)),
                    )
                    // Calm filter tabs (no dividing border underneath)
                    .child(filter_bar)
                    // Single-line airy scrollable rows
                    .child(
                        div()
                            .id("palette-list-scroll")
                            .track_scroll(&shell.command_palette.scroll)
                            .flex_1()
                            .min_h_0()
                            .max_h(px(390.0))
                            .overflow_y_scrollbar()
                            .px(px(10.0))
                            .pb(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .children(rows),
                    )
                    // Whisper keyboard footer bar (matches reference symmetry)
                    .child(
                        div()
                            .h(px(42.0))
                            .px(px(16.0))
                            .flex_none()
                            .border_t_1()
                            .border_color(hairline)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(mini_kbd("↑", is_dark, &tokens))
                                            .child(mini_kbd("↓", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .pl(px(2.0))
                                                    .text_size(px(12.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("navigate"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(mini_kbd("↵", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("run"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(mini_kbd("esc", is_dark, &tokens))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(tokens.text_faint)
                                            .child("close"),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// Bare crisp icon lane matching the reference (no heavy square tiles around every glyph).
fn render_palette_icon(
    icon: &PaletteIcon,
    is_active: bool,
    is_sel: bool,
    tokens: &ThemeTokens,
    _kt: &gpui_kit::component::Theme,
) -> AnyElement {
    let base_color = if is_sel {
        tokens.text
    } else {
        tokens.text_muted
    };
    let slot = || {
        div()
            .w(px(22.0))
            .h(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
    };
    match icon {
        PaletteIcon::Glyph(name) => slot()
            .child(
                Icon::new(if is_active { IconName::Check } else { *name })
                    .size(px(15.0))
                    .text_color(if is_active && !is_sel {
                        tokens.text_muted
                    } else {
                        base_color
                    }),
            )
            .into_any_element(),
        PaletteIcon::Rewind => slot()
            .child(
                Icon::new(IconName::RotateCcw)
                    .size(px(14.5))
                    .text_color(if is_sel {
                        tokens.text
                    } else {
                        tokens.text_faint
                    }),
            )
            .into_any_element(),
        PaletteIcon::File { name } => {
            let (ico, col) = language_icon_and_color(name, tokens);
            slot()
                .child(Icon::new(ico).size(px(15.0)).text_color(col))
                .into_any_element()
        }
        PaletteIcon::Swatches(colors) => div()
            .h(px(18.0))
            .px(px(4.5))
            .flex_none()
            .rounded_full()
            .bg(if tokens.is_dark {
                Hsla::white().opacity(0.05)
            } else {
                Hsla::black().opacity(0.045)
            })
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(2.5))
            .child(
                div()
                    .w(px(6.5))
                    .h(px(6.5))
                    .rounded_full()
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .bg(colors[0]),
            )
            .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(colors[1]))
            .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(colors[2]))
            .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(colors[3]))
            .into_any_element(),
    }
}
