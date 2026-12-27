use crate::mcp_marketplace::render_marketplace_mode_switcher;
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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use term_core::{
    AppearanceMode, InstalledSkill, InstalledSkillLocation, LayoutMode, OmpSkillScope, SkillDetail,
    SkillEntry, WindowMaterial, fetch_skill_detail, fetch_skills_catalog, format_install_count,
    install_skill_to_omp, load_cached_skills_catalog, omp_global_skills_dir,
    omp_project_skills_dir, scan_installed_omp_skills, search_skills_sh,
    uninstall_skill_from_omp,
};

/// Active keyboard focus column inside the cascading marketplace picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarketplaceColumn {
    Sources,
    #[default]
    Skills,
}

/// Left-column source/collection filter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SourceFilter {
    SearchResults,
    #[default]
    AllTime,
    Official,
    Installed,
    Repo(String),
}

impl SourceFilter {
    pub fn id_key(&self) -> String {
        match self {
            Self::SearchResults => "search-results".to_string(),
            Self::AllTime => "all-time".to_string(),
            Self::Official => "official".to_string(),
            Self::Installed => "installed".to_string(),
            Self::Repo(r) => format!("repo-{r}"),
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
            Self::AllTime => "All Time".to_string(),
            Self::Official => "Official".to_string(),
            Self::Installed => "Installed in OMP".to_string(),
            Self::Repo(r) => r.clone(),
        }
    }
}

/// Source row rendered in the left Volt-style navigation column.
#[derive(Debug, Clone)]
pub struct SourceNavItem {
    pub filter: SourceFilter,
    pub label: String,
    pub count: usize,
    pub icon: IconName,
    pub is_repo: bool,
}

/// Skill row rendered in the middle cascading skills column.
#[derive(Debug, Clone)]
pub struct VisibleSkillRow {
    pub entry: SkillEntry,
    pub section: String,
    pub installed_locations: Vec<InstalledSkillLocation>,
    pub local_description: Option<String>,
}

/// Retained state for the `skills.sh` Marketplace overlay, owned by `ShellView`.
pub struct SkillsMarketplaceState {
    pub input: Entity<InputState>,
    pub sources_scroll: ScrollHandle,
    pub skills_scroll: ScrollHandle,
    pub detail_scroll: ScrollHandle,
    pub query: String,
    pub focus_column: MarketplaceColumn,
    pub selected_source: SourceFilter,
    pub selected_skill_id: Option<String>,
    pub catalog: Vec<SkillEntry>,
    pub catalog_page: usize,
    pub catalog_total: usize,
    pub catalog_has_more: bool,
    pub catalog_loading: bool,
    pub catalog_error: Option<String>,
    pub search_results: Vec<SkillEntry>,
    pub search_type: String,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_seq: u64,
    pub installed: Vec<InstalledSkill>,
    pub install_scope: OmpSkillScope,
    pub project_cwd: Option<PathBuf>,
    pub installing_ids: HashSet<String>,
    pub detail_cache: HashMap<String, Result<SkillDetail, String>>,
    pub detail_loading_id: Option<String>,
    pub detail_seq: u64,
    pub status_banner: Option<(String, bool)>,
    pub _input_sub: Subscription,
    pub _catalog_task: Option<Task<()>>,
    pub _search_task: Option<Task<()>>,
    pub _detail_task: Option<Task<()>>,
}

impl SkillsMarketplaceState {
    pub fn new(window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search skills.sh…"));
        let _input_sub = cx.subscribe_in(&input, window, |this, state, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let next_query = state.read(cx).value().to_string();
                this.on_marketplace_query_changed(next_query, window, cx);
            }
        });
        Self {
            input,
            sources_scroll: ScrollHandle::new(),
            skills_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            query: String::new(),
            focus_column: MarketplaceColumn::Skills,
            selected_source: SourceFilter::AllTime,
            selected_skill_id: None,
            catalog: Vec::new(),
            catalog_page: 0,
            catalog_total: 0,
            catalog_has_more: false,
            catalog_loading: false,
            catalog_error: None,
            search_results: Vec::new(),
            search_type: String::new(),
            search_loading: false,
            search_error: None,
            search_seq: 0,
            installed: Vec::new(),
            install_scope: OmpSkillScope::Global,
            project_cwd: None,
            installing_ids: HashSet::new(),
            detail_cache: HashMap::new(),
            detail_loading_id: None,
            detail_seq: 0,
            status_banner: None,
            _input_sub,
            _catalog_task: None,
            _search_task: None,
            _detail_task: None,
        }
    }

    pub fn refresh_installed(&mut self) {
        self.installed = scan_installed_omp_skills(self.project_cwd.as_deref());
    }

    pub fn installed_matches_for(&self, entry: &SkillEntry) -> Vec<&InstalledSkill> {
        let id_lower = entry.skill_id.to_ascii_lowercase();
        let name_lower = entry.name.to_ascii_lowercase();
        self.installed
            .iter()
            .filter(|inst| {
                let inst_id = inst.skill_id.to_ascii_lowercase();
                let inst_name = inst.name.to_ascii_lowercase();
                if let Some(src) = inst.source.as_deref()
                    && src.eq_ignore_ascii_case(&entry.source)
                    && inst_id == id_lower
                {
                    return true;
                }
                inst_id == id_lower || inst_name == id_lower || inst_id == name_lower
            })
            .collect()
    }

    pub fn installed_in_selected_scope(&self, entry: &SkillEntry) -> Option<&InstalledSkill> {
        self.installed_matches_for(entry)
            .into_iter()
            .find(|inst| match self.install_scope {
                OmpSkillScope::Global => {
                    matches!(inst.location, InstalledSkillLocation::OmpGlobal)
                }
                OmpSkillScope::Project => {
                    matches!(inst.location, InstalledSkillLocation::OmpProject)
                }
            })
    }

    pub fn active_pool(&self) -> Vec<SkillEntry> {
        let q = self.query.trim();
        if q.chars().count() >= 2 {
            if !self.search_results.is_empty() {
                return self.search_results.clone();
            }
            // Instant local fallback while live Algolia/semantic search is in flight.
            let q_lower = q.to_ascii_lowercase();
            return self
                .catalog
                .iter()
                .filter(|s| {
                    s.name.to_ascii_lowercase().contains(&q_lower)
                        || s.skill_id.to_ascii_lowercase().contains(&q_lower)
                        || s.source.to_ascii_lowercase().contains(&q_lower)
                })
                .cloned()
                .collect();
        }
        if !q.is_empty() {
            let q_lower = q.to_ascii_lowercase();
            return self
                .catalog
                .iter()
                .filter(|s| {
                    s.name.to_ascii_lowercase().contains(&q_lower)
                        || s.skill_id.to_ascii_lowercase().contains(&q_lower)
                        || s.source.to_ascii_lowercase().contains(&q_lower)
                })
                .cloned()
                .collect();
        }
        self.catalog.clone()
    }

    pub fn build_source_nav(&self) -> Vec<SourceNavItem> {
        let pool = self.active_pool();
        let has_query = self.query.trim().chars().count() >= 2;
        let mut items = Vec::new();

        if has_query {
            items.push(SourceNavItem {
                filter: SourceFilter::SearchResults,
                label: "Search results".to_string(),
                count: pool.len(),
                icon: IconName::Search,
                is_repo: false,
            });
        }

        items.push(SourceNavItem {
            filter: SourceFilter::AllTime,
            label: "All Time".to_string(),
            count: if self.catalog_total > 0 {
                self.catalog_total
            } else {
                self.catalog.len()
            },
            icon: IconName::Sparkles,
            is_repo: false,
        });

        let official_count = self.catalog.iter().filter(|s| s.is_official).count();
        items.push(SourceNavItem {
            filter: SourceFilter::Official,
            label: "Official".to_string(),
            count: official_count,
            icon: IconName::CircleCheck,
            is_repo: false,
        });

        items.push(SourceNavItem {
            filter: SourceFilter::Installed,
            label: "Installed in OMP".to_string(),
            count: self.installed.len(),
            icon: IconName::Check,
            is_repo: false,
        });

        // Aggregate repositories from the active pool sorted by peak installs.
        let mut repo_stats: HashMap<String, (usize, u64)> = HashMap::new();
        for skill in &pool {
            let e = repo_stats.entry(skill.source.clone()).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.max(skill.installs);
        }
        // Ensure a user-requested explicit `--source` stays selectable even if not in page 0.
        if let SourceFilter::Repo(active_repo) = &self.selected_source {
            repo_stats.entry(active_repo.clone()).or_insert((0, u64::MAX));
        }

        let mut repos: Vec<(String, usize, u64)> = repo_stats
            .into_iter()
            .map(|(src, (cnt, top))| (src, cnt, top))
            .collect();
        repos.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)).then_with(|| a.0.cmp(&b.0)));

        for (repo, cnt, _) in repos.into_iter().take(40) {
            items.push(SourceNavItem {
                filter: SourceFilter::Repo(repo.clone()),
                label: repo,
                count: cnt,
                icon: IconName::GitBranch,
                is_repo: true,
            });
        }
        items
    }

    pub fn build_visible_skills(&self) -> Vec<VisibleSkillRow> {
        let q = self.query.trim();
        let q_lower = q.to_ascii_lowercase();

        match &self.selected_source {
            SourceFilter::Installed => {
                let mut rows = Vec::new();
                for inst in &self.installed {
                    if !q_lower.is_empty()
                        && !inst.name.to_ascii_lowercase().contains(&q_lower)
                        && !inst.skill_id.to_ascii_lowercase().contains(&q_lower)
                        && !inst
                            .source
                            .as_deref()
                            .unwrap_or("")
                            .to_ascii_lowercase()
                            .contains(&q_lower)
                    {
                        continue;
                    }
                    let catalog_match = self.catalog.iter().find(|s| {
                        s.skill_id.eq_ignore_ascii_case(&inst.skill_id)
                            && inst
                                .source
                                .as_deref()
                                .is_none_or(|src| src.eq_ignore_ascii_case(&s.source))
                    });
                    let source = inst
                        .source
                        .clone()
                        .or_else(|| catalog_match.map(|c| c.source.clone()))
                        .unwrap_or_else(|| inst.location.short_label().to_string());
                    let entry = SkillEntry {
                        id: format!("installed:{}:{}", inst.location.short_label(), inst.skill_id),
                        source,
                        skill_id: inst.skill_id.clone(),
                        name: inst.name.clone(),
                        installs: catalog_match.map(|c| c.installs).unwrap_or(0),
                        weekly_installs: catalog_match
                            .map(|c| c.weekly_installs.clone())
                            .unwrap_or_default(),
                        is_official: catalog_match.is_some_and(|c| c.is_official),
                    };
                    rows.push(VisibleSkillRow {
                        entry,
                        section: inst.location.label().to_string(),
                        installed_locations: vec![inst.location],
                        local_description: inst.description.clone(),
                    });
                }
                rows
            }
            SourceFilter::SearchResults => {
                let pool = self.active_pool();
                let mut rows = Vec::with_capacity(pool.len());
                for skill in pool {
                    let locs = self
                        .installed_matches_for(&skill)
                        .into_iter()
                        .map(|i| i.location)
                        .collect();
                    let section = if skill.is_official {
                        "Official"
                    } else {
                        "Matching skills"
                    };
                    rows.push(VisibleSkillRow {
                        entry: skill,
                        section: section.to_string(),
                        installed_locations: locs,
                        local_description: None,
                    });
                }
                rows
            }
            SourceFilter::AllTime => {
                let pool = self.active_pool();
                let mut rows = Vec::with_capacity(pool.len());
                for skill in pool {
                    let locs = self
                        .installed_matches_for(&skill)
                        .into_iter()
                        .map(|i| i.location)
                        .collect();
                    rows.push(VisibleSkillRow {
                        entry: skill,
                        section: "All Time Leaderboard".to_string(),
                        installed_locations: locs,
                        local_description: None,
                    });
                }
                rows
            }
            SourceFilter::Official => {
                let pool = self.active_pool();
                let mut rows = Vec::new();
                for skill in pool.into_iter().filter(|s| s.is_official) {
                    let locs = self
                        .installed_matches_for(&skill)
                        .into_iter()
                        .map(|i| i.location)
                        .collect();
                    rows.push(VisibleSkillRow {
                        section: skill.source.clone(),
                        entry: skill,
                        installed_locations: locs,
                        local_description: None,
                    });
                }
                rows
            }
            SourceFilter::Repo(repo) => {
                let pool = self.active_pool();
                let mut official_rows = Vec::new();
                let mut community_rows = Vec::new();
                for skill in pool
                    .into_iter()
                    .filter(|s| s.source.eq_ignore_ascii_case(repo))
                {
                    let locs = self
                        .installed_matches_for(&skill)
                        .into_iter()
                        .map(|i| i.location)
                        .collect();
                    let row = VisibleSkillRow {
                        section: if skill.is_official {
                            "Official".to_string()
                        } else {
                            repo.clone()
                        },
                        entry: skill,
                        installed_locations: locs,
                        local_description: None,
                    };
                    if row.entry.is_official {
                        official_rows.push(row);
                    } else {
                        community_rows.push(row);
                    }
                }
                official_rows.extend(community_rows);
                official_rows
            }
        }
    }

    pub fn resolved_selected_skill(&self, rows: &[VisibleSkillRow]) -> Option<VisibleSkillRow> {
        if let Some(sel_id) = self.selected_skill_id.as_deref()
            && let Some(found) = rows.iter().find(|r| r.entry.id == sel_id)
        {
            return Some(found.clone());
        }
        rows.first().cloned()
    }
}

// ============================================================================
// ShellView Marketplace Controller Methods
// ============================================================================

impl ShellView {
    pub fn open_skills_marketplace(
        &mut self,
        initial_query: Option<String>,
        initial_source: Option<String>,
        cwd_override: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_menu = None;
        self.tab_menu = None;
        self.open_skills_overlay_flag();

        let project_cwd = cwd_override
            .filter(|p| p.is_dir())
            .or_else(|| {
                let focused = self.workspace.focused_cwd();
                focused.is_dir().then_some(focused)
            });
        self.skills_marketplace.project_cwd = project_cwd;
        self.skills_marketplace.refresh_installed();
        self.skills_marketplace.status_banner = None;

        if let Some(src) = initial_source.filter(|s| !s.trim().is_empty()) {
            self.skills_marketplace.selected_source = SourceFilter::Repo(src.trim().to_string());
        } else if initial_query
            .as_deref()
            .is_some_and(|q| q.trim().chars().count() >= 2)
        {
            self.skills_marketplace.selected_source = SourceFilter::SearchResults;
        } else if matches!(
            self.skills_marketplace.selected_source,
            SourceFilter::SearchResults
        ) && self.skills_marketplace.query.trim().chars().count() < 2
        {
            self.skills_marketplace.selected_source = SourceFilter::AllTime;
        }

        if let Some(q) = initial_query {
            let trimmed = q.trim().to_string();
            self.skills_marketplace.query = trimmed.clone();
            self.skills_marketplace
                .input
                .update(cx, |state, cx| state.set_value(trimmed.clone(), window, cx));
            if trimmed.chars().count() >= 2 {
                self.spawn_marketplace_search(trimmed, true, cx);
            }
        }

        let input_focus = self.skills_marketplace.input.read(cx).focus_handle(cx);
        window.focus(&input_focus, cx);

        if self.skills_marketplace.catalog.is_empty() {
            let mut needs_network_refresh = true;
            if let Some((cached, is_fresh)) = load_cached_skills_catalog() {
                self.skills_marketplace.catalog = cached.skills;
                self.skills_marketplace.catalog_page = cached.page;
                self.skills_marketplace.catalog_total = cached.total;
                self.skills_marketplace.catalog_has_more = cached.has_more;
                self.ensure_selected_skill_detail_loaded(cx);
                needs_network_refresh = !is_fresh;
            }
            if needs_network_refresh && !self.skills_marketplace.catalog_loading {
                self.load_marketplace_catalog_page(0, false, cx);
            }
        } else {
            self.ensure_selected_skill_detail_loaded(cx);
        }
        cx.notify();
    }

    pub fn load_marketplace_catalog_page(
        &mut self,
        page: usize,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        self.skills_marketplace.catalog_loading = true;
        self.skills_marketplace.catalog_error = None;
        cx.notify();

        self.skills_marketplace._catalog_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_skills_catalog(page) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.skills_marketplace.catalog_loading = false;
                match res {
                    Ok(cat) => {
                        view.skills_marketplace.catalog_page = cat.page;
                        view.skills_marketplace.catalog_total = cat.total;
                        view.skills_marketplace.catalog_has_more = cat.has_more;
                        if append {
                            let existing: HashSet<String> = view
                                .skills_marketplace
                                .catalog
                                .iter()
                                .map(|s| s.id.clone())
                                .collect();
                            for skill in cat.skills {
                                if !existing.contains(&skill.id) {
                                    view.skills_marketplace.catalog.push(skill);
                                }
                            }
                        } else {
                            view.skills_marketplace.catalog = cat.skills;
                        }
                        view.skills_marketplace.catalog_error = None;
                        view.ensure_selected_skill_detail_loaded(cx);
                    }
                    Err(err) => {
                        view.skills_marketplace.catalog_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn on_marketplace_query_changed(
        &mut self,
        next_query: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.skills_marketplace.query == next_query {
            return;
        }
        self.skills_marketplace.query = next_query.clone();
        let trimmed = next_query.trim().to_string();
        if trimmed.chars().count() >= 2 {
            self.skills_marketplace.selected_source = SourceFilter::SearchResults;
            self.skills_marketplace.selected_skill_id = None;
            self.spawn_marketplace_search(trimmed, false, cx);
        } else {
            self.skills_marketplace.search_seq = self.skills_marketplace.search_seq.wrapping_add(1);
            self.skills_marketplace._search_task = None;
            self.skills_marketplace.search_loading = false;
            self.skills_marketplace.search_error = None;
            self.skills_marketplace.search_results.clear();
            if matches!(
                self.skills_marketplace.selected_source,
                SourceFilter::SearchResults
            ) {
                self.skills_marketplace.selected_source = SourceFilter::AllTime;
            }
            self.ensure_selected_skill_detail_loaded(cx);
        }
        cx.notify();
    }

    fn spawn_marketplace_search(
        &mut self,
        query: String,
        immediate: bool,
        cx: &mut Context<Self>,
    ) {
        self.skills_marketplace.search_seq = self.skills_marketplace.search_seq.wrapping_add(1);
        let seq = self.skills_marketplace.search_seq;
        self.skills_marketplace.search_loading = true;
        self.skills_marketplace.search_error = None;

        self.skills_marketplace._search_task = Some(cx.spawn(async move |this, cx| {
            if !immediate {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
            }
            let q_bg = query.clone();
            let res = cx
                .background_executor()
                .spawn(async move { search_skills_sh(&q_bg, 60) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.skills_marketplace.search_seq != seq {
                    return;
                }
                view.skills_marketplace.search_loading = false;
                match res {
                    Ok(search_res) => {
                        view.skills_marketplace.search_results = search_res.skills;
                        view.skills_marketplace.search_type = search_res.search_type;
                        view.skills_marketplace.search_error = None;
                        view.ensure_selected_skill_detail_loaded(cx);
                    }
                    Err(err) => {
                        view.skills_marketplace.search_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn select_marketplace_source(&mut self, filter: SourceFilter, cx: &mut Context<Self>) {
        if self.skills_marketplace.selected_source != filter {
            self.skills_marketplace.selected_source = filter;
            self.skills_marketplace.selected_skill_id = None;
            self.skills_marketplace.skills_scroll.scroll_to_item(0);
            self.ensure_selected_skill_detail_loaded(cx);
            cx.notify();
        }
    }

    pub fn select_marketplace_skill(&mut self, skill_id: String, cx: &mut Context<Self>) {
        if self.skills_marketplace.selected_skill_id.as_deref() != Some(skill_id.as_str()) {
            self.skills_marketplace.selected_skill_id = Some(skill_id);
            self.skills_marketplace.detail_scroll.scroll_to_item(0);
            self.ensure_selected_skill_detail_loaded(cx);
            cx.notify();
        }
    }

    pub fn ensure_selected_skill_detail_loaded(&mut self, cx: &mut Context<Self>) {
        let rows = self.skills_marketplace.build_visible_skills();
        let Some(selected) = self.skills_marketplace.resolved_selected_skill(&rows) else {
            return;
        };
        let entry = selected.entry;
        self.skills_marketplace.selected_skill_id = Some(entry.id.clone());

        // For locally installed skills, load SKILL.md directly from disk if available.
        if let Some(inst) = self
            .skills_marketplace
            .installed_matches_for(&entry)
            .into_iter()
            .next()
        {
            let md_path = inst.path.join("SKILL.md");
            if let Ok(raw) = std::fs::read_to_string(&md_path) {
                let (name, description, body) = term_core::parse_skill_frontmatter(&raw);
                self.skills_marketplace.detail_cache.insert(
                    entry.id.clone(),
                    Ok(SkillDetail {
                        name,
                        description,
                        markdown_body: body,
                        raw_markdown: raw,
                        repo_path: Some(md_path.display().to_string()),
                    }),
                );
                return;
            }
        }

        if self.skills_marketplace.detail_cache.contains_key(&entry.id) {
            return;
        }
        if self.skills_marketplace.detail_loading_id.as_deref() == Some(entry.id.as_str()) {
            return;
        }

        self.skills_marketplace.detail_seq = self.skills_marketplace.detail_seq.wrapping_add(1);
        let seq = self.skills_marketplace.detail_seq;
        let cache_key = entry.id.clone();
        let source = entry.source.clone();
        let skill_slug = entry.skill_id.clone();
        self.skills_marketplace.detail_loading_id = Some(cache_key.clone());

        self.skills_marketplace._detail_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_skill_detail(&source, &skill_slug) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.skills_marketplace.detail_loading_id.as_deref()
                    == Some(cache_key.as_str())
                {
                    view.skills_marketplace.detail_loading_id = None;
                }
                view.skills_marketplace.detail_cache.insert(
                    cache_key,
                    res.map_err(|e| e.to_string()),
                );
                if view.skills_marketplace.detail_seq == seq {
                    cx.notify();
                }
            });
        }));
    }

    pub fn retry_selected_skill_detail(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.skills_marketplace.selected_skill_id.clone() {
            self.skills_marketplace.detail_cache.remove(&id);
            self.skills_marketplace.detail_loading_id = None;
            self.ensure_selected_skill_detail_loaded(cx);
            cx.notify();
        }
    }

    pub fn install_marketplace_skill(&mut self, entry: SkillEntry, cx: &mut Context<Self>) {
        if self.skills_marketplace.installing_ids.contains(&entry.id) {
            return;
        }
        let scope = self.skills_marketplace.install_scope;
        let project_cwd = self.skills_marketplace.project_cwd.clone();
        let skill_key = entry.id.clone();
        let display_name = entry.name.clone();
        self.skills_marketplace
            .installing_ids
            .insert(skill_key.clone());
        self.skills_marketplace.status_banner = Some((
            format!("Installing {display_name} to OMP ({})…", scope.label()),
            false,
        ));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { install_skill_to_omp(&entry, scope, project_cwd.as_deref()) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.skills_marketplace.installing_ids.remove(&skill_key);
                view.skills_marketplace.refresh_installed();
                match res {
                    Ok(outcome) => {
                        let short_path = shorten_home_path(&outcome.install_dir);
                        let msg = format!(
                            "Installed {display_name} into OMP ({short_path}, {} file{})",
                            outcome.files_copied,
                            if outcome.files_copied == 1 { "" } else { "s" }
                        );
                        view.skills_marketplace.status_banner = Some((msg.clone(), false));
                        view.show_toast(format!("Installed {display_name} to OMP"), cx);
                    }
                    Err(err) => {
                        view.skills_marketplace.status_banner =
                            Some((format!("Install failed: {err}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn uninstall_marketplace_skill(
        &mut self,
        install_path: PathBuf,
        display_name: String,
        cx: &mut Context<Self>,
    ) {
        let project_cwd = self.skills_marketplace.project_cwd.clone();
        match uninstall_skill_from_omp(&install_path, project_cwd.as_deref()) {
            Ok(()) => {
                self.skills_marketplace.refresh_installed();
                self.skills_marketplace.status_banner =
                    Some((format!("Removed {display_name} from OMP"), false));
                self.show_toast(format!("Removed {display_name} from OMP"), cx);
            }
            Err(err) => {
                self.skills_marketplace.status_banner =
                    Some((format!("Uninstall failed: {err}"), true));
            }
        }
        cx.notify();
    }

    /// Keyboard navigation handler invoked from `ShellView::capture_palette_key_down`
    /// while `ActiveOverlay::SkillsMarketplace` is active.
    pub fn handle_skills_marketplace_key(
        &mut self,
        key: &str,
        shift: bool,
        platform: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "escape" => {
                self.close_overlays(window, cx);
                true
            }
            "tab" => {
                self.skills_marketplace.focus_column = match self.skills_marketplace.focus_column {
                    MarketplaceColumn::Sources => MarketplaceColumn::Skills,
                    MarketplaceColumn::Skills => MarketplaceColumn::Sources,
                };
                let _ = shift;
                cx.notify();
                true
            }
            "left" if platform || self.skills_marketplace.query.is_empty() => {
                self.skills_marketplace.focus_column = MarketplaceColumn::Sources;
                cx.notify();
                true
            }
            "right" if platform || self.skills_marketplace.query.is_empty() => {
                self.skills_marketplace.focus_column = MarketplaceColumn::Skills;
                cx.notify();
                true
            }
            "up" | "down" => {
                let delta: isize = if key == "up" { -1 } else { 1 };
                match self.skills_marketplace.focus_column {
                    MarketplaceColumn::Sources => {
                        let sources = self.skills_marketplace.build_source_nav();
                        if !sources.is_empty() {
                            let cur = sources
                                .iter()
                                .position(|s| s.filter == self.skills_marketplace.selected_source)
                                .unwrap_or(0);
                            let next = ((cur as isize + delta).rem_euclid(sources.len() as isize))
                                as usize;
                            let next_filter = sources[next].filter.clone();
                            self.select_marketplace_source(next_filter, cx);
                            self.skills_marketplace.sources_scroll.scroll_to_item(next);
                        }
                    }
                    MarketplaceColumn::Skills => {
                        let rows = self.skills_marketplace.build_visible_skills();
                        if !rows.is_empty() {
                            let cur = self
                                .skills_marketplace
                                .selected_skill_id
                                .as_deref()
                                .and_then(|id| rows.iter().position(|r| r.entry.id == id))
                                .unwrap_or(0);
                            let next =
                                ((cur as isize + delta).rem_euclid(rows.len() as isize)) as usize;
                            let next_id = rows[next].entry.id.clone();
                            self.select_marketplace_skill(next_id, cx);
                            self.skills_marketplace.skills_scroll.scroll_to_item(next);
                        }
                    }
                }
                true
            }
            "enter" => {
                if self.skills_marketplace.focus_column == MarketplaceColumn::Sources {
                    self.skills_marketplace.focus_column = MarketplaceColumn::Skills;
                    cx.notify();
                } else {
                    let rows = self.skills_marketplace.build_visible_skills();
                    if let Some(sel) = self.skills_marketplace.resolved_selected_skill(&rows) {
                        if self
                            .skills_marketplace
                            .installed_in_selected_scope(&sel.entry)
                            .is_none()
                        {
                            self.install_marketplace_skill(sel.entry, cx);
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

// ============================================================================
// Skills Marketplace Rendering (Volt-inspired cascading dark/light surface)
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

fn render_sparkline(weekly: &[u64], accent: Hsla, muted: Hsla) -> AnyElement {
    let max_val = weekly.iter().copied().max().unwrap_or(1).max(1) as f32;
    div()
        .h(px(16.0))
        .flex()
        .items_end()
        .gap(px(2.0))
        .children(weekly.iter().enumerate().map(|(ix, &v)| {
            let ratio = (v as f32 / max_val).clamp(0.14, 1.0);
            let bar_h = 3.0 + ratio * 13.0;
            let is_recent = ix + 2 >= weekly.len();
            div()
                .w(px(3.5))
                .h(px(bar_h))
                .rounded(px(1.5))
                .bg(if is_recent {
                    accent.opacity(0.85)
                } else {
                    muted.opacity(0.35)
                })
        }))
        .into_any_element()
}

fn render_markdown_preview(
    body: &str,
    is_dark: bool,
    tokens: &ThemeTokens,
) -> Vec<AnyElement> {
    let mut elements: Vec<AnyElement> = Vec::new();
    let mut in_code = false;
    let mut code_lines: Vec<String> = Vec::new();
    let code_bg = if is_dark {
        Hsla::white().opacity(0.045)
    } else {
        Hsla::black().opacity(0.04)
    };
    let code_border = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };

    let flush_code = |lines: &mut Vec<String>, out: &mut Vec<AnyElement>| {
        if lines.is_empty() {
            return;
        }
        let text = lines.join("\n");
        lines.clear();
        out.push(
            div()
                .w_full()
                .my(px(4.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(7.0))
                .bg(code_bg)
                .border_1()
                .border_color(code_border)
                .font_family(tokens.ui_mono.clone())
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(tokens.text.opacity(0.90))
                .child(text)
                .into_any_element(),
        );
    };

    for raw_line in body.lines().take(160) {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            if in_code {
                flush_code(&mut code_lines, &mut elements);
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(raw_line.to_string());
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            elements.push(
                div()
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text)
                    .child(h1.trim().to_string())
                    .into_any_element(),
            );
        } else if let Some(h2) = trimmed.strip_prefix("## ") {
            elements.push(
                div()
                    .pt(px(8.0))
                    .pb(px(2.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text.opacity(0.95))
                    .child(h2.trim().to_string())
                    .into_any_element(),
            );
        } else if let Some(h3) = trimmed.strip_prefix("### ") {
            elements.push(
                div()
                    .pt(px(6.0))
                    .pb(px(1.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text.opacity(0.92))
                    .child(h3.trim().to_string())
                    .into_any_element(),
            );
        } else if let Some(bullet) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            elements.push(
                div()
                    .w_full()
                    .pl(px(4.0))
                    .flex()
                    .items_start()
                    .gap(px(7.0))
                    .child(
                        div()
                            .pt(px(1.0))
                            .text_size(px(12.0))
                            .text_color(tokens.text_faint)
                            .child("•"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(tokens.text.opacity(0.86))
                            .child(bullet.trim().to_string()),
                    )
                    .into_any_element(),
            );
        } else {
            elements.push(
                div()
                    .w_full()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(tokens.text.opacity(0.86))
                    .child(trimmed.to_string())
                    .into_any_element(),
            );
        }
    }
    flush_code(&mut code_lines, &mut elements);
    elements
}

pub fn render_skills_marketplace(
    shell: &ShellView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let open_t = spring_f32(
        "skills-marketplace-open-t",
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

    // Matte dark/light Volt-inspired layered panels derived from active theme tokens.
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

    let mp = &shell.skills_marketplace;
    let sources = mp.build_source_nav();
    let visible_skills = mp.build_visible_skills();
    let selected_row = mp.resolved_selected_skill(&visible_skills);
    let selected_id = selected_row.as_ref().map(|r| r.entry.id.clone());

    // ── Left Column: Volt-style Search + Sources/Collections List ────────
    let mut source_rows: Vec<AnyElement> = Vec::new();
    let mut inserted_repo_header = false;
    for src in sources {
        if src.is_repo && !inserted_repo_header {
            inserted_repo_header = true;
            source_rows.push(
                div()
                    .w_full()
                    .pt(px(10.0))
                    .pb(px(4.0))
                    .px(px(10.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_faint)
                    .child("Repositories")
                    .into_any_element(),
            );
        }
        let is_sel = src.filter == mp.selected_source;
        let filter_click = src.filter.clone();
        let row_id = SharedString::from(format!("skills-src-{}", src.filter.id_key()));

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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.skills_marketplace.focus_column = MarketplaceColumn::Sources;
                    this.select_marketplace_source(filter_click.clone(), cx);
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
                                    .child(format_install_count(src.count as u64)),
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
                .child(render_marketplace_mode_switcher(false, is_dark, &tokens, cx)),
        )
        // Integrated top search box (Volt style)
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
                .id("skills-sources-scroll")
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

    // ── Middle Column: Cascading Skills List ─────────────────────────────
    let mut skill_rows_els: Vec<AnyElement> = Vec::new();
    let show_source_sublabel = !matches!(mp.selected_source, SourceFilter::Repo(_));

    if mp.catalog_loading && visible_skills.is_empty() {
        skill_rows_els.push(
            div()
                .w_full()
                .py(px(48.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(Spinner::new().small().color(tokens.accent))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(tokens.text_muted)
                        .child("Loading skills.sh catalog…"),
                )
                .into_any_element(),
        );
    } else if let Some(err) = mp
        .search_error
        .as_deref()
        .or(mp.catalog_error.as_deref())
        .filter(|_| visible_skills.is_empty())
    {
        skill_rows_els.push(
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
                        .child("Could not reach skills.sh"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(err.to_string()),
                )
                .child(
                    Button::new("skills-retry-catalog")
                        .outline()
                        .xsmall()
                        .label("Retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_marketplace_catalog_page(0, false, cx);
                        })),
                )
                .into_any_element(),
        );
    } else if visible_skills.is_empty() {
        let empty_title = if matches!(mp.selected_source, SourceFilter::Installed) {
            "No skills installed in OMP"
        } else {
            "No matching skills"
        };
        let empty_hint = if matches!(mp.selected_source, SourceFilter::Installed) {
            "Select any skill from All Time or Search to install it into OMP."
        } else {
            "Try a broader search term or switch repositories."
        };
        skill_rows_els.push(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(44.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Search)
                        .size(px(16.0))
                        .text_color(tokens.text_faint),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child(empty_title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_faint)
                        .child(empty_hint),
                )
                .into_any_element(),
        );
    } else {
        let mut last_section: Option<String> = None;
        for row in &visible_skills {
            if last_section.as_deref() != Some(row.section.as_str()) {
                let first = last_section.is_none();
                last_section = Some(row.section.clone());
                skill_rows_els.push(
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
            let is_installed = !row.installed_locations.is_empty();
            let is_installing = mp.installing_ids.contains(&row.entry.id);
            let click_id = row.entry.id.clone();

            skill_rows_els.push(
                div()
                    .id(SharedString::from(format!("skills-row-{}", row.entry.id)))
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.skills_marketplace.focus_column = MarketplaceColumn::Skills;
                        this.select_marketplace_skill(click_id.clone(), cx);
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
                                            .child(row.entry.name.clone()),
                                    )
                                    .when(is_installing, |d| {
                                        d.child(Spinner::new().xsmall().color(tokens.accent))
                                    })
                                    .when(!is_installing && is_installed, |d| {
                                        d.child(
                                            Icon::new(IconName::Check)
                                                .size(px(11.5))
                                                .flex_none()
                                                .text_color(kt.success),
                                        )
                                    }),
                            )
                            .when(show_source_sublabel, |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_faint)
                                        .child(row.entry.source.clone()),
                                )
                            }),
                    )
                    .when(row.entry.installs > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(format_install_count(row.entry.installs)),
                        )
                    })
                    .into_any_element(),
            );
        }

        if matches!(mp.selected_source, SourceFilter::AllTime)
            && mp.query.trim().is_empty()
            && mp.catalog_has_more
        {
            let next_page = mp.catalog_page + 1;
            skill_rows_els.push(
                div()
                    .w_full()
                    .pt(px(8.0))
                    .pb(px(6.0))
                    .flex()
                    .justify_center()
                    .child(
                        Button::new("skills-load-more")
                            .ghost()
                            .xsmall()
                            .disabled(mp.catalog_loading)
                            .label(if mp.catalog_loading {
                                "Loading…"
                            } else {
                                "Load more skills"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_marketplace_catalog_page(next_page, true, cx);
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
                                .child(format!("{}", visible_skills.len())),
                        ),
                )
                .child(
                    Button::new("skills-refresh-catalog")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .disabled(mp.catalog_loading)
                        .tooltip("Refresh skills.sh catalog")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.skills_marketplace.refresh_installed();
                            this.load_marketplace_catalog_page(0, false, cx);
                        })),
                ),
        )
        .child(
            div()
                .id("skills-list-scroll")
                .track_scroll(&mp.skills_scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .children(skill_rows_els),
        );

    // ── Right Column: Skill Inspector & OMP Installer ────────────────────
    let project_available = mp.project_cwd.as_deref().is_some_and(Path::is_dir);
    let scope_target_path = match mp.install_scope {
        OmpSkillScope::Global => omp_global_skills_dir()
            .map(|p| shorten_home_path(&p))
            .unwrap_or_else(|| "~/.omp/agent/skills".to_string()),
        OmpSkillScope::Project => mp
            .project_cwd
            .as_deref()
            .map(|cwd| shorten_home_path(&omp_project_skills_dir(cwd)))
            .unwrap_or_else(|| ".omp/skills".to_string()),
    };

    let right_column = if let Some(sel) = selected_row {
        let entry = sel.entry;
        let is_installing = mp.installing_ids.contains(&entry.id);
        let installed_in_scope = mp.installed_in_selected_scope(&entry).cloned();
        let other_installed: Vec<InstalledSkill> = mp
            .installed_matches_for(&entry)
            .into_iter()
            .filter(|inst| {
                installed_in_scope
                    .as_ref()
                    .is_none_or(|cur| cur.path != inst.path)
            })
            .cloned()
            .collect();
        let detail_state = mp.detail_cache.get(&entry.id).cloned();
        let detail_loading = mp.detail_loading_id.as_deref() == Some(entry.id.as_str());
        let repo_path_label = detail_state
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(|d| d.repo_path.clone())
            .unwrap_or_else(|| format!("{}/{}", entry.source, entry.skill_id));
        let skills_url = entry.skills_sh_url();
        let github_url = entry.github_repo_url();
        let can_install_direct = entry.github_owner_repo().is_some();

        let install_entry_for_btn = entry.clone();
        let reinstall_entry_for_btn = entry.clone();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(inspector_bg)
            .flex()
            .flex_col()
            // Top inspector header bar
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
                            .child(repo_path_label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new("skills-open-web")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ExternalLink)
                                    .label("skills.sh")
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(&skills_url);
                                    }),
                            )
                            .when_some(github_url, |d, gh| {
                                d.child(
                                    Button::new("skills-open-gh")
                                        .ghost()
                                        .xsmall()
                                        .label("GitHub")
                                        .on_click(move |_, _, cx| {
                                            cx.open_url(&gh);
                                        }),
                                )
                            })
                            .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(hairline))
                            .child(
                                Button::new("skills-close-btn")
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
            // Skill identity & OMP install controls
            .child(
                div()
                    .flex_none()
                    .p(px(16.0))
                    .border_b_1()
                    .border_color(hairline)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // Title + Official badge + Sparkline
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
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
                                                    .child(entry.name.clone()),
                                            )
                                            .when(entry.is_official, |d| {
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
                                                        .child("Official"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .text_size(px(12.0))
                                            .text_color(tokens.text_muted)
                                            .child(entry.source.clone())
                                            .when(entry.installs > 0, |d| {
                                                d.child("·").child(format!(
                                                    "{} installs",
                                                    format_install_count(entry.installs)
                                                ))
                                            }),
                                    ),
                            )
                            .when(!entry.weekly_installs.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .gap(px(3.0))
                                        .child(render_sparkline(
                                            &entry.weekly_installs,
                                            tokens.accent,
                                            tokens.text_faint,
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child("8w activity"),
                                        ),
                                )
                            }),
                    )
                    // Scope toggle + Install / Uninstall buttons
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            // Segmented OMP scope picker (Global vs Project)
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
                                            .id("skills-scope-global")
                                            .h(px(24.0))
                                            .px(px(9.0))
                                            .rounded(px(5.0))
                                            .when(mp.install_scope == OmpSkillScope::Global, |d| {
                                                d.bg(sel_bg)
                                            })
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(if mp.install_scope == OmpSkillScope::Global {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if mp.install_scope == OmpSkillScope::Global {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.skills_marketplace.install_scope =
                                                    OmpSkillScope::Global;
                                                cx.notify();
                                            }))
                                            .child("Global"),
                                    )
                                    .child(
                                        div()
                                            .id("skills-scope-project")
                                            .h(px(24.0))
                                            .px(px(9.0))
                                            .rounded(px(5.0))
                                            .when(
                                                mp.install_scope == OmpSkillScope::Project,
                                                |d| d.bg(sel_bg),
                                            )
                                            .when(!project_available, |d| d.opacity(0.45))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(if mp.install_scope == OmpSkillScope::Project {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if mp.install_scope == OmpSkillScope::Project {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .when(project_available, |d| {
                                                d.on_click(cx.listener(|this, _, _, cx| {
                                                    this.skills_marketplace.install_scope =
                                                        OmpSkillScope::Project;
                                                    cx.notify();
                                                }))
                                            })
                                            .child("Project"),
                                    ),
                            )
                            // Primary action controls
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(is_installing, |d| {
                                        d.child(
                                            Button::new("skills-installing-btn")
                                                .primary()
                                                .small()
                                                .disabled(true)
                                                .label("Installing…"),
                                        )
                                    })
                                    .when(!is_installing && installed_in_scope.is_none(), |d| {
                                        let btn_id =
                                            SharedString::from(format!("skills-install-{}", entry.id));
                                        d.child(
                                            Button::new(btn_id)
                                                .primary()
                                                .small()
                                                .icon(IconName::Download)
                                                .disabled(!can_install_direct)
                                                .label("Install to OMP")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.install_marketplace_skill(
                                                        install_entry_for_btn.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    })
                                    .when_some(
                                        (!is_installing)
                                            .then(|| installed_in_scope.clone())
                                            .flatten(),
                                        |d, inst| {
                                            let rm_path = inst.path.clone();
                                            let rm_name = inst.name.clone();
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
                                            .when(can_install_direct, |d| {
                                                d.child(
                                                    Button::new("skills-reinstall-btn")
                                                        .outline()
                                                        .small()
                                                        .label("Update")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.install_marketplace_skill(
                                                                    reinstall_entry_for_btn.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("skills-uninstall-btn")
                                                    .danger()
                                                    .ghost()
                                                    .small()
                                                    .icon(IconName::Trash)
                                                    .label("Remove")
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.uninstall_marketplace_skill(
                                                                rm_path.clone(),
                                                                rm_name.clone(),
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        },
                                    ),
                            ),
                    )
                    // Secondary installed location note (e.g., ~/.agents/skills)
                    .when(!other_installed.is_empty(), |d| {
                        let summary = other_installed
                            .iter()
                            .map(|i| i.location.label())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let first_other = other_installed[0].clone();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(if is_dark {
                                    Hsla::white().opacity(0.035)
                                } else {
                                    Hsla::black().opacity(0.03)
                                })
                                .border_1()
                                .border_color(hairline)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_muted)
                                        .child(format!("Active in OMP via {summary}")),
                                )
                                .child(
                                    Button::new("skills-remove-other")
                                        .ghost()
                                        .xsmall()
                                        .label("Remove")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.uninstall_marketplace_skill(
                                                first_other.path.clone(),
                                                first_other.name.clone(),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    // Inline status / error feedback banner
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
                                    Button::new("skills-dismiss-status")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::X)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.skills_marketplace.status_banner = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            // Scrollable SKILL.md preview body
            .child(
                div()
                    .id("skills-detail-scroll")
                    .track_scroll(&mp.detail_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(if detail_loading && detail_state.is_none() {
                        div()
                            .w_full()
                            .py(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(Spinner::new().small().color(tokens.accent))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(tokens.text_muted)
                                    .child("Loading SKILL.md…"),
                            )
                            .into_any_element()
                    } else {
                        match detail_state {
                            Some(Ok(detail)) => {
                                let body_els =
                                    render_markdown_preview(&detail.markdown_body, is_dark, &tokens);
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .when_some(
                                        detail.description.or(sel.local_description),
                                        |d, desc| {
                                            d.child(
                                                div()
                                                    .w_full()
                                                    .p(px(10.0))
                                                    .rounded(px(8.0))
                                                    .bg(if is_dark {
                                                        Hsla::white().opacity(0.035)
                                                    } else {
                                                        Hsla::black().opacity(0.03)
                                                    })
                                                    .border_1()
                                                    .border_color(hairline)
                                                    .text_size(px(12.0))
                                                    .line_height(px(17.5))
                                                    .text_color(tokens.text.opacity(0.92))
                                                    .child(desc),
                                            )
                                        },
                                    )
                                    .children(body_els)
                                    .into_any_element()
                            }
                            Some(Err(err)) => div()
                                .w_full()
                                .py(px(24.0))
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(8.0))
                                .when_some(sel.local_description, |d, desc| {
                                    d.child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(tokens.text)
                                            .child(desc),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(tokens.text_muted)
                                        .child(err),
                                )
                                .child(
                                    Button::new("skills-retry-detail")
                                        .outline()
                                        .xsmall()
                                        .label("Retry preview")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.retry_selected_skill_detail(cx);
                                        })),
                                )
                                .into_any_element(),
                            None => div()
                                .w_full()
                                .py(px(24.0))
                                .text_size(px(12.0))
                                .text_color(tokens.text_faint)
                                .child("Select a skill to inspect its SKILL.md.")
                                .into_any_element(),
                        }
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
                            .child("Skills Marketplace"),
                    )
                    .child(
                        Button::new("skills-close-empty")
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
                        Icon::new(IconName::Sparkles)
                            .size(px(20.0))
                            .text_color(tokens.text_faint),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Discover & install skills.sh skills for OMP"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens.text_faint)
                            .child("Search by name, capability, or repository on the left."),
                    ),
            )
            .into_any_element()
    };

    // ── Modal Backdrop + Outer Shell ─────────────────────────────────────
    Some(
        div()
            .id("skills-marketplace-backdrop")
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
                    .id("skills-marketplace-card")
                    .key_context("SkillsMarketplace")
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
                    // 3-column cascading body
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
                    // Whisper keyboard + OMP path footer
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
                                        Icon::new(IconName::Folder)
                                            .size(px(11.5))
                                            .text_color(tokens.text_faint),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_faint)
                                            .child(scope_target_path),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}
