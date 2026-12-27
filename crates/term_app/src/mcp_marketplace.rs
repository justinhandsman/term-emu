use crate::motion::{modal_spring, spring_f32};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, modal_shadows, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, relative,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use term_core::{
    AppearanceMode, InstalledMcpServer, LayoutMode, McpCategory, McpConfigField,
    McpConfigFieldKind, McpConfigScope, McpMarketplaceEntry, McpTransport, McpTransportOption,
    OmpMcpScope, WindowMaterial, featured_mcp_servers, fetch_mcp_registry_page,
    format_mcp_config_preview, install_mcp_server_to_omp, load_cached_mcp_registry,
    omp_global_mcp_config_path, omp_project_mcp_config_path, scan_installed_omp_mcp_servers,
    search_mcp_registry, uninstall_mcp_server_from_file,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpMarketplaceColumn {
    Sources,
    #[default]
    Servers,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum McpSourceFilter {
    SearchResults,
    #[default]
    Featured,
    Registry,
    Installed,
    RemoteOnly,
    LocalOnly,
    Category(McpCategory),
}

impl McpSourceFilter {
    pub fn id_key(&self) -> String {
        match self {
            Self::SearchResults => "search".to_string(),
            Self::Featured => "featured".to_string(),
            Self::Registry => "registry".to_string(),
            Self::Installed => "installed".to_string(),
            Self::RemoteOnly => "remote".to_string(),
            Self::LocalOnly => "local".to_string(),
            Self::Category(c) => format!("cat-{}", c.id_key()),
        }
    }

    pub fn title(&self, query: &str) -> String {
        match self {
            Self::SearchResults => {
                let q = query.trim();
                if q.is_empty() {
                    "Search results".to_string()
                } else {
                    format!("Results for \"{q}\"")
                }
            }
            Self::Featured => "Featured MCPs".to_string(),
            Self::Registry => "Official Registry".to_string(),
            Self::Installed => "Installed in OMP".to_string(),
            Self::RemoteOnly => "Remote (HTTP / SSE)".to_string(),
            Self::LocalOnly => "Local (stdio)".to_string(),
            Self::Category(c) => c.label().to_string(),
        }
    }

    pub fn from_cli_arg(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "featured" => Some(Self::Featured),
            "registry" | "official" | "all" => Some(Self::Registry),
            "installed" => Some(Self::Installed),
            "remote" | "http" | "sse" => Some(Self::RemoteOnly),
            "local" | "stdio" => Some(Self::LocalOnly),
            "code" | "git" | "code-git" => Some(Self::Category(McpCategory::CodeAndGit)),
            "issues" | "docs" | "issues-docs" => Some(Self::Category(McpCategory::IssuesAndDocs)),
            "cloud" | "data" | "cloud-data" | "db" => {
                Some(Self::Category(McpCategory::CloudAndData))
            }
            "browser" | "web" | "browser-web" => Some(Self::Category(McpCategory::BrowserAndWeb)),
            "design" | "media" | "design-media" => {
                Some(Self::Category(McpCategory::DesignAndMedia))
            }
            "tools" | "local-tools" => Some(Self::Category(McpCategory::LocalTools)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpSourceNavItem {
    pub filter: McpSourceFilter,
    pub label: String,
    pub count: usize,
    pub icon: IconName,
    pub is_category: bool,
}

#[derive(Debug, Clone)]
pub struct VisibleMcpRow {
    pub entry: McpMarketplaceEntry,
    pub section: String,
    pub is_installed: bool,
}

/// Retained state for the MCP Marketplace overlay, owned by `ShellView`.
pub struct McpMarketplaceState {
    pub input: Entity<InputState>,
    pub sources_scroll: ScrollHandle,
    pub servers_scroll: ScrollHandle,
    pub detail_scroll: ScrollHandle,
    pub query: String,
    pub focus_column: McpMarketplaceColumn,
    pub selected_source: McpSourceFilter,
    pub selected_server_id: Option<String>,
    pub selected_transport_ix: usize,
    pub featured: Vec<McpMarketplaceEntry>,
    pub registry: Vec<McpMarketplaceEntry>,
    pub registry_next_cursor: Option<String>,
    pub registry_loading: bool,
    pub registry_error: Option<String>,
    pub search_results: Vec<McpMarketplaceEntry>,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_seq: u64,
    pub installed: Vec<InstalledMcpServer>,
    pub install_scope: OmpMcpScope,
    pub project_cwd: Option<PathBuf>,
    /// Per-field config input values for the currently inspected MCP server.
    pub field_inputs: HashMap<String, Entity<InputState>>,
    pub field_values: BTreeMap<String, String>,
    pub field_subs: Vec<Subscription>,
    pub field_owner_key: Option<String>,
    pub status_banner: Option<(String, bool)>,
    pub _input_sub: Subscription,
    pub _registry_task: Option<Task<()>>,
    pub _search_task: Option<Task<()>>,
}

impl McpMarketplaceState {
    pub fn new(window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search MCP servers…"));
        let _input_sub = cx.subscribe_in(&input, window, |this, state, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let next = state.read(cx).value().to_string();
                this.on_mcp_query_changed(next, window, cx);
            }
        });
        Self {
            input,
            sources_scroll: ScrollHandle::new(),
            servers_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            query: String::new(),
            focus_column: McpMarketplaceColumn::Servers,
            selected_source: McpSourceFilter::Featured,
            selected_server_id: None,
            selected_transport_ix: 0,
            featured: featured_mcp_servers(),
            registry: Vec::new(),
            registry_next_cursor: None,
            registry_loading: false,
            registry_error: None,
            search_results: Vec::new(),
            search_loading: false,
            search_error: None,
            search_seq: 0,
            installed: Vec::new(),
            install_scope: OmpMcpScope::Global,
            project_cwd: None,
            field_inputs: HashMap::new(),
            field_values: BTreeMap::new(),
            field_subs: Vec::new(),
            field_owner_key: None,
            status_banner: None,
            _input_sub,
            _registry_task: None,
            _search_task: None,
        }
    }

    pub fn refresh_installed(&mut self) {
        self.installed = scan_installed_omp_mcp_servers(self.project_cwd.as_deref());
    }

    pub fn installed_matches_for(&self, entry: &McpMarketplaceEntry) -> Vec<&InstalledMcpServer> {
        let key_lower = entry.server_key.to_ascii_lowercase();
        let id_lower = entry.id.to_ascii_lowercase();
        self.installed
            .iter()
            .filter(|inst| {
                let name_lower = inst.entry.name.to_ascii_lowercase();
                name_lower == key_lower || name_lower == id_lower
            })
            .collect()
    }

    pub fn installed_in_selected_scope(
        &self,
        entry: &McpMarketplaceEntry,
    ) -> Option<&InstalledMcpServer> {
        self.installed_matches_for(entry)
            .into_iter()
            .find(|inst| match self.install_scope {
                OmpMcpScope::Global => {
                    inst.is_omp_managed && inst.entry.scope == McpConfigScope::User
                }
                OmpMcpScope::Project => {
                    inst.is_omp_managed && inst.entry.scope == McpConfigScope::Project
                }
            })
    }

    /// Merges featured and live registry/search servers without duplicates (featured first).
    fn combined_catalog(&self) -> Vec<McpMarketplaceEntry> {
        let mut seen = HashSet::new();
        let mut out = Vec::with_capacity(self.featured.len() + self.registry.len());
        for s in &self.featured {
            if seen.insert(s.id.clone()) {
                out.push(s.clone());
            }
        }
        for s in &self.registry {
            if seen.insert(s.id.clone()) {
                out.push(s.clone());
            }
        }
        out
    }

    fn search_pool(&self) -> Vec<McpMarketplaceEntry> {
        let q = self.query.trim().to_ascii_lowercase();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        // Featured matches first so official high-signal servers lead search results.
        for s in &self.featured {
            if matches_query(s, &q) && seen.insert(s.id.clone()) {
                out.push(s.clone());
            }
        }
        for s in &self.search_results {
            if seen.insert(s.id.clone()) {
                out.push(s.clone());
            }
        }
        if self.search_results.is_empty() {
            for s in &self.registry {
                if matches_query(s, &q) && seen.insert(s.id.clone()) {
                    out.push(s.clone());
                }
            }
        }
        out
    }

    pub fn build_source_nav(&self) -> Vec<McpSourceNavItem> {
        let has_query = self.query.trim().chars().count() >= 2;
        let combined = self.combined_catalog();
        let mut items = Vec::new();

        if has_query {
            items.push(McpSourceNavItem {
                filter: McpSourceFilter::SearchResults,
                label: "Search results".to_string(),
                count: self.search_pool().len(),
                icon: IconName::Search,
                is_category: false,
            });
        }

        items.push(McpSourceNavItem {
            filter: McpSourceFilter::Featured,
            label: "Featured".to_string(),
            count: self.featured.len(),
            icon: IconName::Sparkles,
            is_category: false,
        });

        items.push(McpSourceNavItem {
            filter: McpSourceFilter::Registry,
            label: "Official Registry".to_string(),
            count: self.registry.len(),
            icon: IconName::Plug,
            is_category: false,
        });

        items.push(McpSourceNavItem {
            filter: McpSourceFilter::Installed,
            label: "Installed in OMP".to_string(),
            count: self.installed.len(),
            icon: IconName::Check,
            is_category: false,
        });

        items.push(McpSourceNavItem {
            filter: McpSourceFilter::RemoteOnly,
            label: "Remote (HTTP / SSE)".to_string(),
            count: combined.iter().filter(|s| s.is_remote()).count(),
            icon: IconName::ExternalLink,
            is_category: true,
        });

        items.push(McpSourceNavItem {
            filter: McpSourceFilter::LocalOnly,
            label: "Local (stdio)".to_string(),
            count: combined.iter().filter(|s| s.is_local_stdio()).count(),
            icon: IconName::Terminal,
            is_category: true,
        });

        for &cat in McpCategory::ALL {
            let count = combined
                .iter()
                .filter(|s| s.effective_category() == cat)
                .count();
            let icon = match cat {
                McpCategory::CodeAndGit => IconName::GitBranch,
                McpCategory::IssuesAndDocs => IconName::FileText,
                McpCategory::CloudAndData => IconName::Layers,
                McpCategory::BrowserAndWeb => IconName::Search,
                McpCategory::DesignAndMedia => IconName::Sparkles,
                McpCategory::LocalTools => IconName::Terminal,
                McpCategory::Community => IconName::Plug,
            };
            items.push(McpSourceNavItem {
                filter: McpSourceFilter::Category(cat),
                label: cat.label().to_string(),
                count,
                icon,
                is_category: true,
            });
        }

        items
    }

    pub fn build_visible_servers(&self) -> Vec<VisibleMcpRow> {
        let q = self.query.trim().to_ascii_lowercase();

        match &self.selected_source {
            McpSourceFilter::Installed => self
                .installed
                .iter()
                .filter(|inst| {
                    q.is_empty()
                        || inst.entry.name.to_ascii_lowercase().contains(&q)
                        || inst.entry.source.to_ascii_lowercase().contains(&q)
                        || inst
                            .entry
                            .transport
                            .summary()
                            .to_ascii_lowercase()
                            .contains(&q)
                })
                .map(|inst| {
                    let known = self.featured.iter().chain(self.registry.iter()).find(|s| {
                        s.server_key.eq_ignore_ascii_case(&inst.entry.name)
                            || s.id.eq_ignore_ascii_case(&inst.entry.name)
                    });
                    let entry = known.cloned().unwrap_or_else(|| McpMarketplaceEntry {
                        id: format!("installed:{}:{}", inst.entry.source, inst.entry.name),
                        server_key: inst.entry.name.clone(),
                        title: inst.entry.name.clone(),
                        description: format!(
                            "Configured in {} ({})",
                            inst.entry.source,
                            inst.entry.transport.summary()
                        ),
                        version: inst.entry.scope.label().to_string(),
                        category: None,
                        is_featured: false,
                        website_url: None,
                        repository_url: None,
                        transports: vec![McpTransportOption {
                            label: inst.entry.transport.kind_label().to_string(),
                            transport: inst.entry.transport.clone(),
                            package_identifier: None,
                            fields: vec![],
                        }],
                    });
                    VisibleMcpRow {
                        entry,
                        section: inst.entry.source.clone(),
                        is_installed: true,
                    }
                })
                .collect(),
            McpSourceFilter::SearchResults => self
                .search_pool()
                .into_iter()
                .map(|entry| {
                    let is_installed = !self.installed_matches_for(&entry).is_empty();
                    let section = if entry.is_featured {
                        "Featured"
                    } else {
                        "Official MCP Registry"
                    };
                    VisibleMcpRow {
                        entry,
                        section: section.to_string(),
                        is_installed,
                    }
                })
                .collect(),
            McpSourceFilter::Featured => {
                let mut rows = Vec::new();
                for entry in &self.featured {
                    if !q.is_empty() && !matches_query(entry, &q) {
                        continue;
                    }
                    let is_installed = !self.installed_matches_for(entry).is_empty();
                    rows.push(VisibleMcpRow {
                        section: entry.effective_category().label().to_string(),
                        entry: entry.clone(),
                        is_installed,
                    });
                }
                rows.sort_by(|a, b| {
                    a.section
                        .cmp(&b.section)
                        .then_with(|| a.entry.title.cmp(&b.entry.title))
                });
                rows
            }
            McpSourceFilter::Registry => self
                .registry
                .iter()
                .filter(|s| q.is_empty() || matches_query(s, &q))
                .map(|entry| {
                    let is_installed = !self.installed_matches_for(entry).is_empty();
                    VisibleMcpRow {
                        entry: entry.clone(),
                        section: "registry.modelcontextprotocol.io".to_string(),
                        is_installed,
                    }
                })
                .collect(),
            McpSourceFilter::RemoteOnly => self
                .combined_catalog()
                .into_iter()
                .filter(|s| s.is_remote() && (q.is_empty() || matches_query(s, &q)))
                .map(|entry| {
                    let is_installed = !self.installed_matches_for(&entry).is_empty();
                    let section = if entry.is_featured {
                        "Featured Remote"
                    } else {
                        "Registry Remote"
                    };
                    VisibleMcpRow {
                        entry,
                        section: section.to_string(),
                        is_installed,
                    }
                })
                .collect(),
            McpSourceFilter::LocalOnly => self
                .combined_catalog()
                .into_iter()
                .filter(|s| s.is_local_stdio() && (q.is_empty() || matches_query(s, &q)))
                .map(|entry| {
                    let is_installed = !self.installed_matches_for(&entry).is_empty();
                    let section = if entry.is_featured {
                        "Featured Local"
                    } else {
                        "Registry Local"
                    };
                    VisibleMcpRow {
                        entry,
                        section: section.to_string(),
                        is_installed,
                    }
                })
                .collect(),
            McpSourceFilter::Category(cat) => self
                .combined_catalog()
                .into_iter()
                .filter(|s| s.effective_category() == *cat && (q.is_empty() || matches_query(s, &q)))
                .map(|entry| {
                    let is_installed = !self.installed_matches_for(&entry).is_empty();
                    let section = if entry.is_featured {
                        "Featured"
                    } else {
                        "Official MCP Registry"
                    };
                    VisibleMcpRow {
                        entry,
                        section: section.to_string(),
                        is_installed,
                    }
                })
                .collect(),
        }
    }

    pub fn resolved_selected_server(&self, rows: &[VisibleMcpRow]) -> Option<VisibleMcpRow> {
        if let Some(id) = self.selected_server_id.as_deref()
            && let Some(found) = rows.iter().find(|r| r.entry.id == id)
        {
            return Some(found.clone());
        }
        rows.first().cloned()
    }

    pub fn sync_field_inputs(
        &mut self,
        owner_key: &str,
        fields: &[McpConfigField],
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        if self.field_owner_key.as_deref() == Some(owner_key) {
            return;
        }
        self.field_owner_key = Some(owner_key.to_string());
        self.field_inputs.clear();
        self.field_values.clear();
        self.field_subs.clear();

        for field in fields {
            let initial = field.default_value.clone().unwrap_or_default();
            if !initial.is_empty() {
                self.field_values.insert(field.name.clone(), initial.clone());
            }
            let placeholder = if field.is_secret {
                format!("Enter {} (or ${{ENV_VAR}})", field.name)
            } else {
                field
                    .default_value
                    .clone()
                    .unwrap_or_else(|| format!("Enter {}", field.name))
            };
            let entity = cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(placeholder);
                if !initial.is_empty() {
                    st.set_value(initial, window, cx);
                }
                st
            });
            let field_name = field.name.clone();
            let sub = cx.subscribe_in(&entity, window, move |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let v = state.read(cx).value().to_string();
                    this.mcp_marketplace.field_values.insert(field_name.clone(), v);
                    cx.notify();
                }
            });
            self.field_inputs.insert(field.name.clone(), entity);
            self.field_subs.push(sub);
        }
    }
}

fn matches_query(entry: &McpMarketplaceEntry, q_lower: &str) -> bool {
    entry.title.to_ascii_lowercase().contains(q_lower)
        || entry.server_key.to_ascii_lowercase().contains(q_lower)
        || entry.id.to_ascii_lowercase().contains(q_lower)
        || entry.description.to_ascii_lowercase().contains(q_lower)
}

// ============================================================================
// ShellView MCP Marketplace Controller Methods
// ============================================================================

impl ShellView {
    pub fn open_mcp_marketplace(
        &mut self,
        initial_query: Option<String>,
        initial_category: Option<String>,
        cwd_override: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_menu = None;
        self.tab_menu = None;
        self.open_mcp_overlay_flag();

        let project_cwd = cwd_override
            .filter(|p| p.is_dir())
            .or_else(|| {
                let focused = self.workspace.focused_cwd();
                focused.is_dir().then_some(focused)
            });
        self.mcp_marketplace.project_cwd = project_cwd;
        self.mcp_marketplace.refresh_installed();
        self.mcp_marketplace.status_banner = None;

        if let Some(cat_str) = initial_category.as_deref()
            && let Some(flt) = McpSourceFilter::from_cli_arg(cat_str)
        {
            self.mcp_marketplace.selected_source = flt;
        } else if initial_query
            .as_deref()
            .is_some_and(|q| q.trim().chars().count() >= 2)
        {
            self.mcp_marketplace.selected_source = McpSourceFilter::SearchResults;
        } else if matches!(
            self.mcp_marketplace.selected_source,
            McpSourceFilter::SearchResults
        ) && self.mcp_marketplace.query.trim().chars().count() < 2
        {
            self.mcp_marketplace.selected_source = McpSourceFilter::Featured;
        }

        if let Some(q) = initial_query {
            let trimmed = q.trim().to_string();
            self.mcp_marketplace.query = trimmed.clone();
            self.mcp_marketplace
                .input
                .update(cx, |state, cx| state.set_value(trimmed.clone(), window, cx));
            if trimmed.chars().count() >= 2 {
                self.spawn_mcp_registry_search(trimmed, true, cx);
            }
        }

        let input_focus = self.mcp_marketplace.input.read(cx).focus_handle(cx);
        window.focus(&input_focus, cx);

        if self.mcp_marketplace.registry.is_empty() {
            let mut needs_refresh = true;
            if let Some((cached, is_fresh)) = load_cached_mcp_registry() {
                self.mcp_marketplace.registry = cached.servers;
                self.mcp_marketplace.registry_next_cursor = cached.next_cursor;
                needs_refresh = !is_fresh;
            }
            if needs_refresh && !self.mcp_marketplace.registry_loading {
                self.load_mcp_registry_page(None, false, cx);
            }
        }

        self.sync_selected_mcp_fields(window, cx);
        cx.notify();
    }

    pub fn load_mcp_registry_page(
        &mut self,
        cursor: Option<String>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        self.mcp_marketplace.registry_loading = true;
        self.mcp_marketplace.registry_error = None;
        cx.notify();

        self.mcp_marketplace._registry_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_mcp_registry_page(cursor.as_deref(), 50) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.mcp_marketplace.registry_loading = false;
                match res {
                    Ok(page) => {
                        view.mcp_marketplace.registry_next_cursor = page.next_cursor;
                        if append {
                            let existing: HashSet<String> = view
                                .mcp_marketplace
                                .registry
                                .iter()
                                .map(|s| s.id.clone())
                                .collect();
                            for srv in page.servers {
                                if !existing.contains(&srv.id) {
                                    view.mcp_marketplace.registry.push(srv);
                                }
                            }
                        } else {
                            view.mcp_marketplace.registry = page.servers;
                        }
                        view.mcp_marketplace.registry_error = None;
                    }
                    Err(err) => {
                        view.mcp_marketplace.registry_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn on_mcp_query_changed(
        &mut self,
        next_query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_marketplace.query == next_query {
            return;
        }
        self.mcp_marketplace.query = next_query.clone();
        let trimmed = next_query.trim().to_string();
        if trimmed.chars().count() >= 2 {
            self.mcp_marketplace.selected_source = McpSourceFilter::SearchResults;
            self.mcp_marketplace.selected_server_id = None;
            self.mcp_marketplace.selected_transport_ix = 0;
            self.spawn_mcp_registry_search(trimmed, false, cx);
        } else {
            self.mcp_marketplace.search_seq = self.mcp_marketplace.search_seq.wrapping_add(1);
            self.mcp_marketplace._search_task = None;
            self.mcp_marketplace.search_loading = false;
            self.mcp_marketplace.search_error = None;
            self.mcp_marketplace.search_results.clear();
            if matches!(
                self.mcp_marketplace.selected_source,
                McpSourceFilter::SearchResults
            ) {
                self.mcp_marketplace.selected_source = McpSourceFilter::Featured;
            }
        }
        self.sync_selected_mcp_fields(window, cx);
        cx.notify();
    }

    fn spawn_mcp_registry_search(
        &mut self,
        query: String,
        immediate: bool,
        cx: &mut Context<Self>,
    ) {
        self.mcp_marketplace.search_seq = self.mcp_marketplace.search_seq.wrapping_add(1);
        let seq = self.mcp_marketplace.search_seq;
        self.mcp_marketplace.search_loading = true;
        self.mcp_marketplace.search_error = None;

        self.mcp_marketplace._search_task = Some(cx.spawn(async move |this, cx| {
            if !immediate {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
            }
            let q_bg = query.clone();
            let res = cx
                .background_executor()
                .spawn(async move { search_mcp_registry(&q_bg, 50) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.mcp_marketplace.search_seq != seq {
                    return;
                }
                view.mcp_marketplace.search_loading = false;
                match res {
                    Ok(page) => {
                        view.mcp_marketplace.search_results = page.servers;
                        view.mcp_marketplace.search_error = None;
                    }
                    Err(err) => {
                        view.mcp_marketplace.search_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn select_mcp_source(
        &mut self,
        filter: McpSourceFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_marketplace.selected_source != filter {
            self.mcp_marketplace.selected_source = filter;
            self.mcp_marketplace.selected_server_id = None;
            self.mcp_marketplace.selected_transport_ix = 0;
            self.mcp_marketplace.servers_scroll.scroll_to_item(0);
            self.sync_selected_mcp_fields(window, cx);
            cx.notify();
        }
    }

    pub fn select_mcp_server(
        &mut self,
        server_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_marketplace.selected_server_id.as_deref() != Some(server_id.as_str()) {
            self.mcp_marketplace.selected_server_id = Some(server_id);
            self.mcp_marketplace.selected_transport_ix = 0;
            self.mcp_marketplace.detail_scroll.scroll_to_item(0);
            self.sync_selected_mcp_fields(window, cx);
            cx.notify();
        }
    }

    pub fn select_mcp_transport(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_marketplace.selected_transport_ix != ix {
            self.mcp_marketplace.selected_transport_ix = ix;
            self.sync_selected_mcp_fields(window, cx);
            cx.notify();
        }
    }

    fn sync_selected_mcp_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.mcp_marketplace.build_visible_servers();
        let Some(sel) = self.mcp_marketplace.resolved_selected_server(&rows) else {
            return;
        };
        let ix = self
            .mcp_marketplace
            .selected_transport_ix
            .min(sel.entry.transports.len().saturating_sub(1));
        self.mcp_marketplace.selected_transport_ix = ix;
        let owner_key = format!("{}#{}", sel.entry.id, ix);
        let fields = sel
            .entry
            .transports
            .get(ix)
            .map(|t| t.fields.clone())
            .unwrap_or_default();
        self.mcp_marketplace
            .sync_field_inputs(&owner_key, &fields, window, cx);
    }

    pub fn install_selected_mcp_server(&mut self, cx: &mut Context<Self>) {
        let rows = self.mcp_marketplace.build_visible_servers();
        let Some(sel) = self.mcp_marketplace.resolved_selected_server(&rows) else {
            return;
        };
        let entry = sel.entry;
        let ix = self
            .mcp_marketplace
            .selected_transport_ix
            .min(entry.transports.len().saturating_sub(1));
        let Some(option) = entry.transports.get(ix) else {
            return;
        };

        // Check required fields are provided (unless they have a default).
        let missing: Vec<String> = option
            .fields
            .iter()
            .filter(|f| {
                f.is_required
                    && self
                        .mcp_marketplace
                        .field_values
                        .get(&f.name)
                        .map(|s| s.trim().is_empty())
                        .unwrap_or(true)
                    && f.default_value.as_deref().unwrap_or("").is_empty()
            })
            .map(|f| f.name.clone())
            .collect();
        if !missing.is_empty() {
            self.mcp_marketplace.status_banner = Some((
                format!("Fill required field(s) first: {}", missing.join(", ")),
                true,
            ));
            cx.notify();
            return;
        }

        let scope = self.mcp_marketplace.install_scope;
        let project_cwd = self.mcp_marketplace.project_cwd.clone();
        match install_mcp_server_to_omp(
            &entry.server_key,
            option,
            &self.mcp_marketplace.field_values,
            scope,
            project_cwd.as_deref(),
        ) {
            Ok(outcome) => {
                self.mcp_marketplace.refresh_installed();
                let short_path = shorten_home_path(&outcome.config_path);
                self.mcp_marketplace.status_banner = Some((
                    format!("Installed \"{}\" to OMP ({short_path})", outcome.server_key),
                    false,
                ));
                self.show_toast(format!("Installed MCP {} to OMP", entry.title), cx);
            }
            Err(err) => {
                self.mcp_marketplace.status_banner =
                    Some((format!("Install failed: {err}"), true));
            }
        }
        cx.notify();
    }

    pub fn uninstall_mcp_server(
        &mut self,
        server_key: String,
        config_path: PathBuf,
        display_title: String,
        cx: &mut Context<Self>,
    ) {
        match uninstall_mcp_server_from_file(&server_key, &config_path) {
            Ok(true) => {
                self.mcp_marketplace.refresh_installed();
                self.mcp_marketplace.status_banner =
                    Some((format!("Removed \"{server_key}\" from OMP"), false));
                self.show_toast(format!("Removed MCP {display_title} from OMP"), cx);
            }
            Ok(false) => {
                self.mcp_marketplace.status_banner = Some((
                    format!("\"{server_key}\" was not found in {}", shorten_home_path(&config_path)),
                    true,
                ));
            }
            Err(err) => {
                self.mcp_marketplace.status_banner =
                    Some((format!("Remove failed: {err}"), true));
            }
        }
        cx.notify();
    }

    pub fn handle_mcp_marketplace_key(
        &mut self,
        key: &str,
        platform: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Don't hijack typing keys when one of the config field inputs is focused!
        let field_focused = self
            .mcp_marketplace
            .field_inputs
            .values()
            .any(|ent| ent.read(cx).focus_handle(cx).is_focused(window));
        if field_focused {
            if key == "escape" {
                let search_focus = self.mcp_marketplace.input.read(cx).focus_handle(cx);
                window.focus(&search_focus, cx);
                return true;
            }
            return false;
        }

        match key {
            "escape" => {
                self.close_overlays(window, cx);
                true
            }
            "tab" => {
                self.mcp_marketplace.focus_column = match self.mcp_marketplace.focus_column {
                    McpMarketplaceColumn::Sources => McpMarketplaceColumn::Servers,
                    McpMarketplaceColumn::Servers => McpMarketplaceColumn::Sources,
                };
                cx.notify();
                true
            }
            "left" if platform || self.mcp_marketplace.query.is_empty() => {
                self.mcp_marketplace.focus_column = McpMarketplaceColumn::Sources;
                cx.notify();
                true
            }
            "right" if platform || self.mcp_marketplace.query.is_empty() => {
                self.mcp_marketplace.focus_column = McpMarketplaceColumn::Servers;
                cx.notify();
                true
            }
            "up" | "down" => {
                let delta: isize = if key == "up" { -1 } else { 1 };
                match self.mcp_marketplace.focus_column {
                    McpMarketplaceColumn::Sources => {
                        let sources = self.mcp_marketplace.build_source_nav();
                        if !sources.is_empty() {
                            let cur = sources
                                .iter()
                                .position(|s| s.filter == self.mcp_marketplace.selected_source)
                                .unwrap_or(0);
                            let next =
                                ((cur as isize + delta).rem_euclid(sources.len() as isize)) as usize;
                            let next_filter = sources[next].filter.clone();
                            self.select_mcp_source(next_filter, window, cx);
                            self.mcp_marketplace.sources_scroll.scroll_to_item(next);
                        }
                    }
                    McpMarketplaceColumn::Servers => {
                        let rows = self.mcp_marketplace.build_visible_servers();
                        if !rows.is_empty() {
                            let cur = self
                                .mcp_marketplace
                                .selected_server_id
                                .as_deref()
                                .and_then(|id| rows.iter().position(|r| r.entry.id == id))
                                .unwrap_or(0);
                            let next =
                                ((cur as isize + delta).rem_euclid(rows.len() as isize)) as usize;
                            let next_id = rows[next].entry.id.clone();
                            self.select_mcp_server(next_id, window, cx);
                            self.mcp_marketplace.servers_scroll.scroll_to_item(next);
                        }
                    }
                }
                true
            }
            "enter" => {
                if self.mcp_marketplace.focus_column == McpMarketplaceColumn::Sources {
                    self.mcp_marketplace.focus_column = McpMarketplaceColumn::Servers;
                    cx.notify();
                } else {
                    self.install_selected_mcp_server(cx);
                }
                true
            }
            _ => false,
        }
    }
}

// ============================================================================
// MCP Marketplace Rendering (Volt-inspired cascading surface + Skills/MCP switch)
// ============================================================================

fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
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
        .h(px(20.0))
        .min_w(px(20.0))
        .px(px(5.0))
        .rounded(px(4.5))
        .bg(cap_bg)
        .border_1()
        .border_color(cap_border)
        .flex()
        .items_center()
        .justify_center()
        .font_family(tokens.ui_sans.clone())
        .text_size(px(10.5))
        .text_color(tokens.text_muted)
        .child(key)
        .into_any_element()
}

pub fn render_marketplace_mode_switcher(
    active_mcp: bool,
    is_dark: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let track_bg = if is_dark {
        Hsla::white().opacity(0.045)
    } else {
        Hsla::black().opacity(0.04)
    };
    let sel_bg = if is_dark {
        Hsla::white().opacity(0.11)
    } else {
        Hsla::black().opacity(0.08)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
    div()
        .w_full()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(track_bg)
        .border_1()
        .border_color(hairline)
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(
            div()
                .id("mp-switch-skills")
                .flex_1()
                .h(px(24.0))
                .rounded(px(5.0))
                .when(!active_mcp, |d| d.bg(sel_bg))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(if !active_mcp {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if !active_mcp {
                    tokens.text
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.is_skills_marketplace_open() {
                        this.open_skills_marketplace(None, None, None, window, cx);
                    }
                }))
                .child(Icon::new(IconName::Sparkles).size(px(11.5)))
                .child("Skills"),
        )
        .child(
            div()
                .id("mp-switch-mcp")
                .flex_1()
                .h(px(24.0))
                .rounded(px(5.0))
                .when(active_mcp, |d| d.bg(sel_bg))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(if active_mcp {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active_mcp {
                    tokens.text
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.is_mcp_marketplace_open() {
                        this.open_mcp_marketplace(None, None, None, window, cx);
                    }
                }))
                .child(Icon::new(IconName::Plug).size(px(11.5)))
                .child("MCP"),
        )
        .into_any_element()
}

pub fn render_mcp_marketplace(
    shell: &ShellView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let open_t = spring_f32(
        "mcp-marketplace-open-t",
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
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();

    let panel_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0D0D0F), 0.48)
            .opacity(if is_solid { 1.0 } else { 0.95 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let sidebar_bg = if is_dark {
        mix_hsla(panel_bg, rgb_hex(0x09090B), 0.25)
    } else {
        mix_hsla(panel_bg, Hsla::black(), 0.02)
    };
    let inspector_bg = if is_dark {
        mix_hsla(panel_bg, Hsla::white(), 0.015)
    } else {
        panel_bg
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.11)
    } else {
        Hsla::black().opacity(0.12)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
    let sel_bg = if is_dark {
        Hsla::white().opacity(0.095)
    } else {
        Hsla::black().opacity(0.075)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.045)
    } else {
        Hsla::black().opacity(0.038)
    };
    let code_bg = if is_dark {
        Hsla::white().opacity(0.04)
    } else {
        Hsla::black().opacity(0.035)
    };

    let mp = &shell.mcp_marketplace;
    let sources = mp.build_source_nav();
    let visible_servers = mp.build_visible_servers();
    let selected_row = mp.resolved_selected_server(&visible_servers);
    let selected_id = selected_row.as_ref().map(|r| r.entry.id.clone());

    // ── Left Column: Mode Switch + Search + Collections/Categories ───────
    let mut source_rows: Vec<AnyElement> = Vec::new();
    let mut inserted_cat_header = false;
    for src in sources {
        if src.is_category && !inserted_cat_header {
            inserted_cat_header = true;
            source_rows.push(
                div()
                    .w_full()
                    .pt(px(10.0))
                    .pb(px(4.0))
                    .px(px(10.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_faint)
                    .child("Categories")
                    .into_any_element(),
            );
        }
        let is_sel = src.filter == mp.selected_source;
        let filter_click = src.filter.clone();
        let row_id = SharedString::from(format!("mcp-src-{}", src.filter.id_key()));

        source_rows.push(
            div()
                .id(row_id)
                .w_full()
                .h(px(34.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .when(is_sel, |d| d.bg(sel_bg))
                .when(!is_sel, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.mcp_marketplace.focus_column = McpMarketplaceColumn::Sources;
                    this.select_mcp_source(filter_click.clone(), window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(src.icon)
                                .size(px(14.0))
                                .flex_none()
                                .text_color(if is_sel {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(if is_sel {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_sel {
                                    tokens.text
                                } else {
                                    tokens.text.opacity(0.86)
                                })
                                .child(src.label),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .when(src.count > 0, |d| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .child(format!("{}", src.count)),
                            )
                        })
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(12.0))
                                .text_color(if is_sel {
                                    tokens.text_muted
                                } else {
                                    tokens.text_faint.opacity(0.65)
                                }),
                        ),
                )
                .into_any_element(),
        );
    }

    let left_column = div()
        .w(px(248.0))
        .flex_none()
        .h_full()
        .bg(sidebar_bg)
        .border_r_1()
        .border_color(hairline)
        .flex()
        .flex_col()
        // Skills / MCP switcher strip
        .child(
            div()
                .h(px(46.0))
                .px(px(10.0))
                .flex_none()
                .border_b_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .child(render_marketplace_mode_switcher(true, is_dark, &tokens, cx)),
        )
        // Volt-style integrated search input
        .child(
            div()
                .h(px(42.0))
                .px(px(12.0))
                .flex_none()
                .border_b_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Icon::new(IconName::Search)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Input::new(&mp.input)
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true)
                                .small(),
                        ),
                )
                .when(mp.search_loading, |d| {
                    d.child(Spinner::new().xsmall().color(tokens.accent))
                }),
        )
        .child(
            div()
                .id("mcp-sources-scroll")
                .track_scroll(&mp.sources_scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .children(source_rows),
        );

    // ── Middle Column: Cascading MCP Servers List ────────────────────────
    let mut server_rows_els: Vec<AnyElement> = Vec::new();
    if mp.registry_loading && visible_servers.is_empty() {
        server_rows_els.push(
            div()
                .w_full()
                .py(px(48.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(Spinner::new().small().color(tokens.accent))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(tokens.text_muted)
                        .child("Loading official MCP Registry…"),
                )
                .into_any_element(),
        );
    } else if let Some(err) = mp
        .search_error
        .as_deref()
        .or(mp.registry_error.as_deref())
        .filter(|_| visible_servers.is_empty())
    {
        server_rows_els.push(
            div()
                .w_full()
                .p(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(18.0))
                        .text_color(kt.warning),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child("Could not reach MCP Registry"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(err.to_string()),
                )
                .child(
                    Button::new("mcp-retry-registry")
                        .outline()
                        .xsmall()
                        .label("Retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_mcp_registry_page(None, false, cx);
                        })),
                )
                .into_any_element(),
        );
    } else if visible_servers.is_empty() {
        server_rows_els.push(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(44.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Plug)
                        .size(px(16.0))
                        .text_color(tokens.text_faint),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child(if matches!(mp.selected_source, McpSourceFilter::Installed) {
                            "No MCP servers configured in OMP"
                        } else {
                            "No matching MCP servers"
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_faint)
                        .child("Select any server from Featured or Search to install it."),
                )
                .into_any_element(),
        );
    } else {
        let mut last_sec: Option<String> = None;
        for row in &visible_servers {
            if last_sec.as_deref() != Some(row.section.as_str()) {
                let first = last_sec.is_none();
                last_sec = Some(row.section.clone());
                server_rows_els.push(
                    div()
                        .w_full()
                        .pt(px(if first { 4.0 } else { 10.0 }))
                        .pb(px(4.0))
                        .px(px(10.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_faint)
                        .child(row.section.clone())
                        .into_any_element(),
                );
            }
            let is_sel = selected_id.as_deref() == Some(row.entry.id.as_str());
            let click_id = row.entry.id.clone();
            let badge = row.entry.primary_transport_badge();

            server_rows_els.push(
                div()
                    .id(SharedString::from(format!("mcp-row-{}", row.entry.id)))
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .when(is_sel, |d| d.bg(sel_bg))
                    .when(!is_sel, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.mcp_marketplace.focus_column = McpMarketplaceColumn::Servers;
                        this.select_mcp_server(click_id.clone(), window, cx);
                    }))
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
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(if is_sel {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if is_sel {
                                                tokens.text
                                            } else {
                                                tokens.text.opacity(0.90)
                                            })
                                            .child(row.entry.title.clone()),
                                    )
                                    .when(row.is_installed, |d| {
                                        d.child(
                                            Icon::new(IconName::Check)
                                                .size(px(11.5))
                                                .flex_none()
                                                .text_color(kt.success),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .child(row.entry.id.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(5.5))
                            .py(px(1.5))
                            .rounded(px(4.5))
                            .bg(if is_dark {
                                Hsla::white().opacity(0.06)
                            } else {
                                Hsla::black().opacity(0.05)
                            })
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.0))
                            .text_color(tokens.text_muted)
                            .child(badge),
                    )
                    .into_any_element(),
            );
        }

        if matches!(mp.selected_source, McpSourceFilter::Registry)
            && mp.query.trim().is_empty()
            && let Some(cursor) = mp.registry_next_cursor.clone()
        {
            server_rows_els.push(
                div()
                    .w_full()
                    .pt(px(8.0))
                    .pb(px(6.0))
                    .flex()
                    .justify_center()
                    .child(
                        Button::new("mcp-load-more")
                            .ghost()
                            .xsmall()
                            .disabled(mp.registry_loading)
                            .label(if mp.registry_loading {
                                "Loading…"
                            } else {
                                "Load more servers"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_mcp_registry_page(Some(cursor.clone()), true, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
    }

    let middle_column = div()
        .w(px(302.0))
        .flex_none()
        .h_full()
        .bg(panel_bg)
        .border_r_1()
        .border_color(hairline)
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(46.0))
                .px(px(12.0))
                .flex_none()
                .border_b_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(mp.selected_source.title(&mp.query)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.0))
                                .text_color(tokens.text_faint)
                                .child(format!("{}", visible_servers.len())),
                        ),
                )
                .child(
                    Button::new("mcp-refresh-registry")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .disabled(mp.registry_loading)
                        .tooltip("Refresh official MCP Registry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp_marketplace.refresh_installed();
                            this.load_mcp_registry_page(None, false, cx);
                        })),
                ),
        )
        .child(
            div()
                .id("mcp-list-scroll")
                .track_scroll(&mp.servers_scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .children(server_rows_els),
        );

    // ── Right Column: MCP Server Inspector, Config Fields & OMP Installer ─
    let project_available = mp.project_cwd.as_deref().is_some_and(Path::is_dir);
    let target_path_label = match mp.install_scope {
        OmpMcpScope::Global => omp_global_mcp_config_path()
            .map(|p| shorten_home_path(&p))
            .unwrap_or_else(|| "~/.omp/agent/mcp.json".to_string()),
        OmpMcpScope::Project => mp
            .project_cwd
            .as_deref()
            .map(|cwd| shorten_home_path(&omp_project_mcp_config_path(cwd)))
            .unwrap_or_else(|| ".omp/mcp.json".to_string()),
    };

    let right_column = if let Some(sel) = selected_row {
        let entry = sel.entry;
        let active_ix = mp
            .selected_transport_ix
            .min(entry.transports.len().saturating_sub(1));
        let active_opt = entry.transports.get(active_ix);
        let installed_in_scope = mp.installed_in_selected_scope(&entry).cloned();
        let other_installed: Vec<InstalledMcpServer> = mp
            .installed_matches_for(&entry)
            .into_iter()
            .filter(|inst| {
                installed_in_scope
                    .as_ref()
                    .is_none_or(|cur| cur.config_path != inst.config_path)
            })
            .cloned()
            .collect();
        let preview_json = active_opt
            .map(|opt| format_mcp_config_preview(&entry.server_key, opt, &mp.field_values))
            .unwrap_or_default();

        let website_url = entry.website_url.clone();
        let repo_url = entry.repository_url.clone();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(inspector_bg)
            .flex()
            .flex_col()
            // Top inspector header
            .child(
                div()
                    .h(px(46.0))
                    .px(px(14.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .text_color(tokens.text_faint)
                            .child(format!("{} · {}", entry.id, entry.version)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when_some(website_url, |d, u| {
                                d.child(
                                    Button::new("mcp-open-web")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::ExternalLink)
                                        .label("Docs")
                                        .on_click(move |_, _, cx| cx.open_url(&u)),
                                )
                            })
                            .when_some(repo_url, |d, u| {
                                d.child(
                                    Button::new("mcp-open-repo")
                                        .ghost()
                                        .xsmall()
                                        .label("GitHub")
                                        .on_click(move |_, _, cx| cx.open_url(&u)),
                                )
                            })
                            .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(hairline))
                            .child(
                                Button::new("mcp-close-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::X)
                                    .tooltip("Close (Esc)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_overlays(window, cx);
                                    })),
                            ),
                    ),
            )
            // Identity + Scope + Install action block
            .child(
                div()
                    .flex_none()
                    .p(px(16.0))
                    .border_b_1()
                    .border_color(hairline)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(16.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child(entry.title.clone()),
                                    )
                                    .when(entry.is_featured, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .px(px(6.5))
                                                .py(px(1.5))
                                                .rounded(px(5.0))
                                                .bg(tokens.accent.opacity(0.14))
                                                .border_1()
                                                .border_color(tokens.accent.opacity(0.35))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.accent)
                                                .child("Featured"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(code_bg)
                                            .border_1()
                                            .border_color(hairline)
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .child(entry.server_key.clone()),
                                    ),
                            )
                            .when(!entry.description.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(12.0))
                                        .line_height(px(17.5))
                                        .text_color(tokens.text_muted)
                                        .child(entry.description.clone()),
                                )
                            }),
                    )
                    // Scope toggle + Install / Update / Remove
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .p(px(2.0))
                                    .rounded(px(7.0))
                                    .bg(if is_dark {
                                        Hsla::white().opacity(0.05)
                                    } else {
                                        Hsla::black().opacity(0.045)
                                    })
                                    .border_1()
                                    .border_color(hairline)
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("mcp-scope-global")
                                            .h(px(24.0))
                                            .px(px(9.0))
                                            .rounded(px(5.0))
                                            .when(mp.install_scope == OmpMcpScope::Global, |d| {
                                                d.bg(sel_bg)
                                            })
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(if mp.install_scope == OmpMcpScope::Global {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if mp.install_scope == OmpMcpScope::Global {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mcp_marketplace.install_scope =
                                                    OmpMcpScope::Global;
                                                cx.notify();
                                            }))
                                            .child("Global"),
                                    )
                                    .child(
                                        div()
                                            .id("mcp-scope-project")
                                            .h(px(24.0))
                                            .px(px(9.0))
                                            .rounded(px(5.0))
                                            .when(mp.install_scope == OmpMcpScope::Project, |d| {
                                                d.bg(sel_bg)
                                            })
                                            .when(!project_available, |d| d.opacity(0.45))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(if mp.install_scope == OmpMcpScope::Project {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if mp.install_scope == OmpMcpScope::Project {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .when(project_available, |d| {
                                                d.on_click(cx.listener(|this, _, _, cx| {
                                                    this.mcp_marketplace.install_scope =
                                                        OmpMcpScope::Project;
                                                    cx.notify();
                                                }))
                                            })
                                            .child("Project"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(installed_in_scope.is_none(), |d| {
                                        let btn_id =
                                            SharedString::from(format!("mcp-install-{}", entry.id));
                                        d.child(
                                            Button::new(btn_id)
                                                .primary()
                                                .small()
                                                .icon(IconName::Download)
                                                .label("Install to OMP")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.install_selected_mcp_server(cx);
                                                })),
                                        )
                                    })
                                    .when_some(installed_in_scope.clone(), |d, inst| {
                                        let rm_key = inst.entry.name.clone();
                                        let rm_path = inst.config_path.clone();
                                        let rm_title = entry.title.clone();
                                        d.child(
                                            div()
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(kt.success.opacity(0.13))
                                                .border_1()
                                                .border_color(kt.success.opacity(0.32))
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    Icon::new(IconName::Check)
                                                        .size(px(12.0))
                                                        .text_color(kt.success),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(kt.success)
                                                        .child("Installed"),
                                                ),
                                        )
                                        .child(
                                            Button::new("mcp-update-btn")
                                                .outline()
                                                .small()
                                                .label("Update")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.install_selected_mcp_server(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("mcp-remove-btn")
                                                .danger()
                                                .ghost()
                                                .small()
                                                .icon(IconName::Trash)
                                                .label("Remove")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.uninstall_mcp_server(
                                                        rm_key.clone(),
                                                        rm_path.clone(),
                                                        rm_title.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .when(!other_installed.is_empty(), |d| {
                        let summary = other_installed
                            .iter()
                            .map(|i| i.entry.source.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        d.child(
                            div()
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(code_bg)
                                .border_1()
                                .border_color(hairline)
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(format!("Also configured in {summary}")),
                        )
                    })
                    .when_some(mp.status_banner.as_ref(), |d, (msg, is_err)| {
                        let tint = if *is_err { kt.danger } else { kt.success };
                        d.child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(tint.opacity(0.11))
                                .border_1()
                                .border_color(tint.opacity(0.28))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .text_color(if *is_err { kt.danger } else { tokens.text })
                                        .child(msg.clone()),
                                )
                                .child(
                                    Button::new("mcp-dismiss-status")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::X)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mcp_marketplace.status_banner = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            // Scrollable Transport Selector + Env/Header Inputs + Live mcp.json Preview
            .child(
                div()
                    .id("mcp-detail-scroll")
                    .track_scroll(&mp.detail_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    // Transport selector (when multiple transports are offered)
                    .when(entry.transports.len() > 1, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text_faint)
                                        .child("Transport"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .children(entry.transports.iter().enumerate().map(
                                            |(ix, opt)| {
                                                let active = ix == active_ix;
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "mcp-tr-{}-{}",
                                                        entry.id, ix
                                                    )))
                                                    .h(px(28.0))
                                                    .px(px(10.0))
                                                    .rounded(px(6.0))
                                                    .bg(if active { sel_bg } else { code_bg })
                                                    .border_1()
                                                    .border_color(if active {
                                                        tokens.accent.opacity(0.55)
                                                    } else {
                                                        hairline
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .text_size(px(11.5))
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
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.select_mcp_transport(
                                                                ix, window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(opt.label.clone())
                                            },
                                        )),
                                ),
                        )
                    })
                    // Active endpoint / command summary
                    .when_some(active_opt, |d, opt| {
                        let summary_label = match &opt.transport {
                            McpTransport::Stdio { .. } => "Command",
                            McpTransport::Http { .. } => "Streamable HTTP Endpoint",
                            McpTransport::Sse { .. } => "SSE Endpoint",
                        };
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text_faint)
                                        .child(summary_label),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(7.0))
                                        .rounded(px(6.5))
                                        .bg(code_bg)
                                        .border_1()
                                        .border_color(hairline)
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.5))
                                        .text_color(tokens.text.opacity(0.92))
                                        .child(opt.transport.summary()),
                                ),
                        )
                    })
                    // Dynamic configuration fields (env vars, headers, CLI args)
                    .when_some(
                        active_opt.filter(|o| !o.fields.is_empty()),
                        |d, opt| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text_faint)
                                            .child("Configuration"),
                                    )
                                    .children(opt.fields.iter().map(|field| {
                                        let kind_tag = match field.kind {
                                            McpConfigFieldKind::EnvVar => "env",
                                            McpConfigFieldKind::Header => "header",
                                            McpConfigFieldKind::PackageArg => "arg",
                                        };
                                        let input_ent = mp.field_inputs.get(&field.name).cloned();
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(tokens.text)
                                                            .child(field.name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(5.0))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(code_bg)
                                                            .text_size(px(9.5))
                                                            .text_color(tokens.text_faint)
                                                            .child(kind_tag),
                                                    )
                                                    .when(field.is_required, |r| {
                                                        r.child(
                                                            div()
                                                                .text_size(px(10.0))
                                                                .text_color(kt.warning)
                                                                .child("required"),
                                                        )
                                                    }),
                                            )
                                            .when(!field.description.is_empty(), |r| {
                                                r.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(tokens.text_faint)
                                                        .child(field.description.clone()),
                                                )
                                            })
                                            .when_some(input_ent, |r, ent| {
                                                r.child(Input::new(&ent).small())
                                            })
                                    })),
                            )
                        },
                    )
                    // Exact `mcp.json` preview block
                    .when(!preview_json.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text_faint)
                                        .child("OMP mcp.json preview"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(px(7.0))
                                        .bg(code_bg)
                                        .border_1()
                                        .border_color(hairline)
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.0))
                                        .line_height(px(16.0))
                                        .text_color(tokens.text.opacity(0.88))
                                        .child(preview_json),
                                ),
                        )
                    }),
            )
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(inspector_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(46.0))
                    .px(px(14.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("MCP Marketplace"),
                    )
                    .child(
                        Button::new("mcp-close-empty")
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlays(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(
                        Icon::new(IconName::Plug)
                            .size(px(20.0))
                            .text_color(tokens.text_faint),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Discover & install MCP servers for OMP"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens.text_faint)
                            .child("Browse Featured servers or search the official MCP Registry."),
                    ),
            )
            .into_any_element()
    };

    Some(
        div()
            .id("mcp-marketplace-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(px(if is_dock { 46.0 } else { 0.0 }))
            .overflow_hidden()
            .bg(Hsla::black().opacity((if is_dock { 0.28 } else { 0.42 }) * t))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(
                div()
                    .id("mcp-marketplace-card")
                    .key_context("McpMarketplace")
                    .relative()
                    .top(px((1.0 - t) * 14.0))
                    .w(px(980.0))
                    .max_w(relative(0.94))
                    .h(px(600.0))
                    .max_h(relative(0.86))
                    .rounded(px(14.0))
                    .opacity(t)
                    .bg(panel_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(modal_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .items_stretch()
                            .child(left_column)
                            .child(middle_column)
                            .child(right_column),
                    )
                    .child(
                        div()
                            .h(px(36.0))
                            .px(px(14.0))
                            .flex_none()
                            .border_t_1()
                            .border_color(hairline)
                            .bg(sidebar_bg)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(14.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(mini_kbd("↑", is_dark, &tokens))
                                            .child(mini_kbd("↓", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .pl(px(2.0))
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("navigate"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(mini_kbd("⇥", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .pl(px(2.0))
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("pane"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(mini_kbd("↵", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("install"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(mini_kbd("esc", is_dark, &tokens))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .child("close"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::FileText)
                                            .size(px(11.5))
                                            .text_color(tokens.text_faint),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_faint)
                                            .child(target_path_label),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}
