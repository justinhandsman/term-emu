use crate::agent::AgentKind;
use crate::split_tree::{
    Direction, PaneDropZone, PaneId, Rect, RemoveResult, SplitAxis, SplitId, SplitNode,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceGitContext {
    pub repo_root: PathBuf,
    pub worktree_path: Option<PathBuf>,
    pub branch: Option<String>,
}

/// Inspects `dir` and its ancestors for a `.git` directory or worktree pointer,
/// extracting repo root and current branch without spawning subprocesses.
pub fn detect_git_context(dir: &Path) -> Option<SpaceGitContext> {
    let mut current = if dir.is_file() {
        dir.parent()?.to_path_buf()
    } else {
        dir.to_path_buf()
    };

    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            let branch = read_git_head_branch(&dot_git.join("HEAD"));
            return Some(SpaceGitContext {
                repo_root: current,
                worktree_path: None,
                branch,
            });
        } else if dot_git.is_file()
            && let Ok(contents) = fs::read_to_string(&dot_git)
            && let Some(raw_path) = contents.trim().strip_prefix("gitdir:")
        {
            let p = PathBuf::from(raw_path.trim());
            let gitdir = if p.is_absolute() { p } else { current.join(p) };
            let branch = read_git_head_branch(&gitdir.join("HEAD"));
            return Some(SpaceGitContext {
                repo_root: current.clone(),
                worktree_path: Some(current),
                branch,
            });
        }

        if !current.pop() {
            return None;
        }
    }
}

fn read_git_head_branch(head_path: &Path) -> Option<String> {
    let content = fs::read_to_string(head_path).ok()?;
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("ref: refs/heads/") {
        Some(rest.to_string())
    } else if let Some(rest) = trimmed.strip_prefix("ref: ") {
        Some(rest.rsplit('/').next().unwrap_or(rest).to_string())
    } else if trimmed.len() >= 7 {
        Some(trimmed[..7].to_string())
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabId(pub Uuid);

impl TabId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for TabId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaneKind {
    #[default]
    Terminal,
    FilePreview { path: PathBuf },
    Settings,
    UsageInsights,
    Automations,
    Agent {
        #[serde(default)]
        agent: AgentKind,
        #[serde(default)]
        session_id: Option<String>,
    },
    Browser {
        #[serde(default)]
        url: String,
    },
    SecretsVault,
    Memory,
    DiffReview {
        #[serde(default)]
        repo_root: PathBuf,
        #[serde(default)]
        focus_path: Option<String>,
        #[serde(default)]
        agent_pane_id: Option<PaneId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneInfo {
    pub id: PaneId,
    pub cwd: PathBuf,
    pub title: Option<String>,
    #[serde(default)]
    pub kind: PaneKind,
}

impl PaneInfo {
    pub fn display_name(&self) -> String {
        match &self.kind {
            PaneKind::Settings => return "Settings".to_string(),
            PaneKind::UsageInsights => return "Usage Insights".to_string(),
            PaneKind::Automations => return "Automations".to_string(),
            PaneKind::Agent { agent, .. } => {
                if let Some(t) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    return t.to_string();
                }
                return agent.pane_title().to_string();
            }
            PaneKind::FilePreview { path } => {
                if let Some(name) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                {
                    return name.to_string();
                }
                return path.display().to_string();
            }
            PaneKind::Browser { url } => {
                if let Some(t) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    return t.to_string();
                }
                return crate::browser_ipc::display_label_for_url(url);
            }
            PaneKind::SecretsVault => return "Secrets Vault".to_string(),
            PaneKind::Memory => return "Shared Memory".to_string(),
            PaneKind::DiffReview { focus_path, .. } => {
                if let Some(p) = focus_path.as_deref().filter(|s| !s.trim().is_empty()) {
                    let short = p.rsplit('/').next().unwrap_or(p);
                    return format!("Diff · {short}");
                }
                return "Diff Review".to_string();
            }
            PaneKind::Terminal => {}
        }
        if let Some(t) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return t.to_string();
        }
        self.cwd
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.cwd.display().to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalTab {
    pub id: TabId,
    pub root: SplitNode,
    pub focused_pane: PaneId,
    pub maximized_pane: Option<PaneId>,
    pub panes: HashMap<PaneId, PaneInfo>,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub color_tag: Option<u8>,
    #[serde(default)]
    pub group: Option<String>,
}

impl TerminalTab {
    pub fn new(cwd: PathBuf) -> Self {
        let pane_id = PaneId::new();
        let mut panes = HashMap::new();
        panes.insert(
            pane_id,
            PaneInfo {
                id: pane_id,
                cwd,
                title: None,
                kind: PaneKind::Terminal,
            },
        );
        Self {
            id: TabId::new(),
            root: SplitNode::leaf(pane_id),
            focused_pane: pane_id,
            maximized_pane: None,
            panes,
            custom_title: None,
            color_tag: None,
            group: None,
        }
    }

    pub fn focused_cwd(&self) -> PathBuf {
        self.panes
            .get(&self.focused_pane)
            .map(|p| p.cwd.clone())
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
    }

    pub fn display_title(&self) -> String {
        if let Some(custom) = self
            .custom_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return custom.to_string();
        }
        self.panes
            .get(&self.focused_pane)
            .map(PaneInfo::display_name)
            .unwrap_or_else(|| "Terminal".to_string())
    }

    pub fn subtitle(&self) -> String {
        let cwd = self.focused_cwd();
        let dir = cwd
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("~");
        let count = self.panes.len();
        if count > 1 {
            format!("{dir} · {count} panes")
        } else {
            dir.to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub tabs: Vec<TerminalTab>,
    pub active_tab_id: TabId,
}

impl WorkspaceState {
    pub fn new(initial_cwd: PathBuf) -> Self {
        let tab = TerminalTab::new(initial_cwd);
        let active_tab_id = tab.id;
        Self {
            tabs: vec![tab],
            active_tab_id,
        }
    }

    pub fn active_tab(&self) -> Option<&TerminalTab> {
        self.tabs.iter().find(|t| t.id == self.active_tab_id).or_else(|| self.tabs.first())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let id = self.active_tab_id;
        if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
            return self.tabs.get_mut(pos);
        }
        self.tabs.first_mut()
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.active_tab().map(|t| t.focused_pane)
    }

    pub fn focused_cwd(&self) -> PathBuf {
        self.active_tab()
            .map(TerminalTab::focused_cwd)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
    }

    pub fn create_tab(&mut self, cwd: PathBuf) -> (TabId, PaneId) {
        let tab = TerminalTab::new(cwd);
        let tab_id = tab.id;
        let pane_id = tab.focused_pane;
        self.tabs.push(tab);
        self.active_tab_id = tab_id;
        (tab_id, pane_id)
    }

    pub fn create_tab_configured(
        &mut self,
        cwd: PathBuf,
        kind: PaneKind,
        title: Option<String>,
        group: Option<String>,
        color_tag: Option<u8>,
        focus: bool,
    ) -> (TabId, PaneId) {
        let mut tab = TerminalTab::new(cwd);
        let tab_id = tab.id;
        let pane_id = tab.focused_pane;
        if let Some(info) = tab.panes.get_mut(&pane_id) {
            if let PaneKind::Agent { agent, .. } = &kind {
                info.title = Some(agent.display_name().to_string());
            }
            info.kind = kind;
        }
        tab.custom_title = title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        tab.group = group
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        tab.color_tag = color_tag.map(|c| c.min(7));
        self.tabs.push(tab);
        if focus {
            self.active_tab_id = tab_id;
        }
        (tab_id, pane_id)
    }

    pub fn rename_tab_group(&mut self, old_name: &str, new_name: &str) -> usize {
        let old_trimmed = old_name.trim();
        let next = {
            let t = new_name.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let mut updated = 0usize;
        for tab in &mut self.tabs {
            if tab
                .group
                .as_deref()
                .is_some_and(|g| g.eq_ignore_ascii_case(old_trimmed))
            {
                tab.group = next.clone();
                updated += 1;
            }
        }
        updated
    }

    pub fn select_tab(&mut self, tab_id: TabId) -> bool {
        if self.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = tab_id;
            true
        } else {
            false
        }
    }

    pub fn select_tab_index(&mut self, index: usize) -> bool {
        if let Some(tab) = self.tabs.get(index) {
            self.active_tab_id = tab.id;
            true
        } else {
            false
        }
    }

    pub fn cycle_tab(&mut self, delta: isize) -> Option<TabId> {
        if self.tabs.len() <= 1 {
            return Some(self.active_tab_id);
        }
        let cur = self
            .tabs
            .iter()
            .position(|t| t.id == self.active_tab_id)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(self.tabs.len() as isize) as usize;
        let id = self.tabs[next].id;
        self.active_tab_id = id;
        Some(id)
    }

    /// Closes `tab_id` and returns removed pane IDs. If it was the last tab, spawns a fresh one.
    pub fn close_tab(&mut self, tab_id: TabId) -> (Vec<PaneId>, Option<PaneId>) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return (Vec::new(), None);
        };
        let fallback_cwd = self.tabs[pos].focused_cwd();
        let removed = self.tabs.remove(pos);
        let removed_panes: Vec<PaneId> = removed.panes.keys().copied().collect();
        if self.tabs.is_empty() {
            let fresh = TerminalTab::new(fallback_cwd);
            let fresh_id = fresh.id;
            let fresh_pane = fresh.focused_pane;
            self.tabs.push(fresh);
            self.active_tab_id = fresh_id;
            return (removed_panes, Some(fresh_pane));
        }
        if self.active_tab_id == tab_id {
            let next_pos = pos.min(self.tabs.len().saturating_sub(1));
            self.active_tab_id = self.tabs[next_pos].id;
        }
        (removed_panes, None)
    }

    /// Splits the active tab's focused pane along `axis` and returns the new `PaneId`.
    pub fn split_focused(&mut self, axis: SplitAxis) -> Option<(PaneId, PathBuf)> {
        let tab = self.active_tab_mut()?;
        let cwd = tab.focused_cwd();
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd: cwd.clone(),
                    title: None,
                    kind: PaneKind::Terminal,
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = None;
            Some((new_pane, cwd))
        } else {
            None
        }
    }

    /// Opens `path` as a new FilePreview split pane in the active tab. If that exact file
    /// is already open in the active tab, focuses its existing pane instead of duplicating it.
    /// Returns `(pane_id, created_new)`.
    pub fn open_file_preview_pane(&mut self, path: PathBuf, axis: SplitAxis) -> Option<(PaneId, bool)> {
        let tab = self.active_tab_mut()?;
        if let Some((&existing_id, _)) = tab
            .panes
            .iter()
            .find(|(_, info)| matches!(&info.kind, PaneKind::FilePreview { path: p } if p == &path))
        {
            tab.focused_pane = existing_id;
            return Some((existing_id, false));
        }
        let cwd = if path.is_dir() {
            path.clone()
        } else {
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| tab.focused_cwd())
        };
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd,
                    title: None,
                    kind: PaneKind::FilePreview { path },
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = None;
            Some((new_pane, true))
        } else {
            None
        }
    }

    /// Replaces the active tab's sole Terminal pane in-place with a FilePreview pane
    /// so opening a file from an empty terminal opens full-pane. Returns `(old_id, new_id)`.
    pub fn replace_single_pane_with_file_preview(
        &mut self,
        path: PathBuf,
    ) -> Option<(PaneId, PaneId)> {
        let tab = self.active_tab_mut()?;
        if tab.root.pane_count() != 1 {
            return None;
        }
        let old_id = tab.root.pane_ids().into_iter().next()?;
        if !matches!(tab.panes.get(&old_id)?.kind, PaneKind::Terminal) {
            return None;
        }
        let cwd = if path.is_dir() {
            path.clone()
        } else {
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| tab.focused_cwd())
        };
        let new_id = PaneId::new();
        tab.panes.remove(&old_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd,
                title: None,
                kind: PaneKind::FilePreview { path },
            },
        );
        tab.root = SplitNode::leaf(new_id);
        tab.focused_pane = new_id;
        tab.maximized_pane = None;
        Some((old_id, new_id))
    }

    /// Updates a `FilePreview` pane's path in-place (e.g. navigating folders inside a folder preview pane).
    pub fn update_file_preview_path(&mut self, pane_id: PaneId, path: PathBuf) -> bool {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id)
                && matches!(info.kind, PaneKind::FilePreview { .. })
            {
                let cwd = if path.is_dir() {
                    path.clone()
                } else {
                    path.parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| info.cwd.clone())
                };
                info.cwd = cwd;
                info.kind = PaneKind::FilePreview { path };
                return true;
            }
        }
        false
    }

    /// Opens a built-in Browser pane split beside the focused pane in the active tab.
    pub fn open_browser_pane(&mut self, url: String, axis: SplitAxis) -> Option<PaneId> {
        self.open_browser_pane_in_tab(None, None, url, axis)
            .map(|(_, pid)| pid)
    }

    /// Opens a built-in browser pane inside a specific tab (or the tab owning `split_anchor`),
    /// falling back to the active tab only when neither is specified. Never switches `active_tab_id`.
    pub fn open_browser_pane_in_tab(
        &mut self,
        target_tab_id: Option<TabId>,
        split_anchor: Option<PaneId>,
        url: String,
        axis: SplitAxis,
    ) -> Option<(TabId, PaneId)> {
        let resolved_tab_id = target_tab_id
            .filter(|tid| self.tabs.iter().any(|t| t.id == *tid))
            .or_else(|| split_anchor.and_then(|pid| self.find_tab_for_pane(pid)))
            .unwrap_or(self.active_tab_id);
        let tab = self.tabs.iter_mut().find(|t| t.id == resolved_tab_id)?;
        let anchor = split_anchor
            .filter(|pid| tab.panes.contains_key(pid))
            .unwrap_or(tab.focused_pane);
        let cwd = tab
            .panes
            .get(&anchor)
            .map(|p| p.cwd.clone())
            .unwrap_or_else(|| tab.focused_cwd());
        let new_pane = PaneId::new();
        if tab.root.split_pane(anchor, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd,
                    title: None,
                    kind: PaneKind::Browser { url },
                },
            );
            if resolved_tab_id == self.active_tab_id {
                tab.focused_pane = new_pane;
                tab.maximized_pane = None;
            }
            Some((resolved_tab_id, new_pane))
        } else {
            None
        }
    }

    pub fn find_tab_for_pane(&self, pane_id: PaneId) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|t| t.panes.contains_key(&pane_id))
            .map(|t| t.id)
    }

    pub fn find_browser_pane_url(&self, pane_id: PaneId) -> Option<(TabId, String)> {
        for tab in &self.tabs {
            if let Some(info) = tab.panes.get(&pane_id)
                && let PaneKind::Browser { url } = &info.kind
            {
                return Some((tab.id, url.clone()));
            }
        }
        None
    }

    pub fn find_browser_pane_in_tab(&self, tab_id: TabId) -> Option<(PaneId, String)> {
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        for (&pid, info) in &tab.panes {
            if let PaneKind::Browser { url } = &info.kind {
                return Some((pid, url.clone()));
            }
        }
        None
    }

    /// Updates a `Browser` pane's stored URL and optional page title.
    pub fn update_browser_pane_meta(
        &mut self,
        pane_id: PaneId,
        url: Option<String>,
        title: Option<String>,
    ) -> bool {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id)
                && let PaneKind::Browser { url: stored_url } = &mut info.kind
            {
                if let Some(u) = url {
                    *stored_url = u;
                }
                if let Some(t) = title {
                    let trimmed = t.trim();
                    info.title = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                return true;
            }
        }
        false
    }

    /// Extracts an existing pane out of its split tree (for floating Picture-in-Picture).
    /// If it was the only pane in its tab, replaces it with a fresh Terminal pane so the
    /// tab stays alive, returning `(extracted_info, optional_replacement_terminal_id)`.
    pub fn extract_pane_for_pip(&mut self, pane_id: PaneId) -> Option<(PaneInfo, Option<PaneId>)> {
        let tab = self.tabs.iter_mut().find(|t| t.panes.contains_key(&pane_id))?;
        if tab.root.pane_count() <= 1 {
            let extracted = tab.panes.remove(&pane_id)?;
            let fallback_id = PaneId::new();
            tab.panes.insert(
                fallback_id,
                PaneInfo {
                    id: fallback_id,
                    cwd: extracted.cwd.clone(),
                    title: None,
                    kind: PaneKind::Terminal,
                },
            );
            tab.root = SplitNode::leaf(fallback_id);
            tab.focused_pane = fallback_id;
            tab.maximized_pane = None;
            return Some((extracted, Some(fallback_id)));
        }

        let extracted = tab.panes.remove(&pane_id)?;
        let _ = tab.root.remove_pane(pane_id);
        if tab.maximized_pane == Some(pane_id) {
            tab.maximized_pane = None;
        }
        if tab.focused_pane == pane_id
            && let Some(next_id) = tab.root.pane_ids().into_iter().next()
        {
            tab.focused_pane = next_id;
        }
        Some((extracted, None))
    }

    /// Docks a previously popped-out Picture-in-Picture pane back into the active tab's split tree.
    pub fn dock_pip_pane(&mut self, info: PaneInfo, axis: SplitAxis) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        let pid = info.id;
        if tab.panes.contains_key(&pid) {
            tab.focused_pane = pid;
            return true;
        }
        if tab.root.split_pane(tab.focused_pane, axis, pid) {
            tab.panes.insert(pid, info);
            tab.focused_pane = pid;
            tab.maximized_pane = None;
            true
        } else {
            false
        }
    }

    /// Returns `(tab_id, pane_id)` of any open `PaneKind::Settings` pane across tabs.
    pub fn find_settings_pane(&self) -> Option<(TabId, PaneId)> {
        if let Some(tab) = self.active_tab()
            && let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Settings))
        {
            return Some((tab.id, pid));
        }
        for tab in &self.tabs {
            if let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Settings))
            {
                return Some((tab.id, pid));
            }
        }
        None
    }

    /// Opens Settings side-by-side in the active tab (splitting next to the focused pane
    /// without maximizing so live terminal/agent panes stay visible for instant preview).
    /// Returns `(pane_id, created_new)`.
    pub fn open_settings_pane(&mut self, axis: SplitAxis) -> Option<(PaneId, bool)> {
        if let Some((tab_id, existing_id)) = self.find_settings_pane() {
            self.select_tab(tab_id);
            if let Some(tab) = self.active_tab_mut() {
                tab.focused_pane = existing_id;
                tab.maximized_pane = None;
            }
            return Some((existing_id, false));
        }
        let tab = self.active_tab_mut()?;
        let cwd = tab.focused_cwd();
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd,
                    title: Some("Settings".to_string()),
                    kind: PaneKind::Settings,
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = None;
            Some((new_pane, true))
        } else {
            None
        }
    }

    /// Replaces the active tab's sole Terminal pane in-place with a Settings pane so
    /// opening Settings from an empty terminal opens full-pane cleanly.
    pub fn replace_single_pane_with_settings(&mut self) -> Option<(PaneId, PaneId)> {
        let tab = self.active_tab_mut()?;
        if tab.root.pane_count() != 1 {
            return None;
        }
        let old_id = tab.root.pane_ids().into_iter().next()?;
        if !matches!(tab.panes.get(&old_id)?.kind, PaneKind::Terminal) {
            return None;
        }
        let cwd = tab.focused_cwd();
        let new_id = PaneId::new();
        tab.panes.remove(&old_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd,
                title: Some("Settings".to_string()),
                kind: PaneKind::Settings,
            },
        );
        tab.root = SplitNode::leaf(new_id);
        tab.focused_pane = new_id;
        tab.maximized_pane = None;
        Some((old_id, new_id))
    }

    /// Returns `(tab_id, pane_id)` of any open `PaneKind::UsageInsights` pane across tabs.
    pub fn find_usage_insights_pane(&self) -> Option<(TabId, PaneId)> {
        if let Some(tab) = self.active_tab()
            && let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::UsageInsights))
        {
            return Some((tab.id, pid));
        }
        for tab in &self.tabs {
            if let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::UsageInsights))
            {
                return Some((tab.id, pid));
            }
        }
        None
    }

    /// Opens Usage Insights full-page in the active tab (maximizing it over active splits
    /// so closing it restores all workspace panes cleanly). Returns `(pane_id, created_new)`.
    pub fn open_usage_insights_pane(&mut self, axis: SplitAxis) -> Option<(PaneId, bool)> {
        if let Some((tab_id, existing_id)) = self.find_usage_insights_pane() {
            self.select_tab(tab_id);
            if let Some(tab) = self.active_tab_mut() {
                tab.focused_pane = existing_id;
                if tab.panes.len() > 1 {
                    tab.maximized_pane = Some(existing_id);
                }
            }
            return Some((existing_id, false));
        }
        let tab = self.active_tab_mut()?;
        let cwd = tab.focused_cwd();
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd,
                    title: Some("Usage Insights".to_string()),
                    kind: PaneKind::UsageInsights,
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = Some(new_pane);
            Some((new_pane, true))
        } else {
            None
        }
    }

    /// Replaces the active tab's sole Terminal pane in-place with a Usage Insights pane.
    pub fn replace_single_pane_with_usage_insights(&mut self) -> Option<(PaneId, PaneId)> {
        let tab = self.active_tab_mut()?;
        if tab.root.pane_count() != 1 {
            return None;
        }
        let old_id = tab.root.pane_ids().into_iter().next()?;
        if !matches!(tab.panes.get(&old_id)?.kind, PaneKind::Terminal) {
            return None;
        }
        let cwd = tab.focused_cwd();
        let new_id = PaneId::new();
        tab.panes.remove(&old_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd,
                title: Some("Usage Insights".to_string()),
                kind: PaneKind::UsageInsights,
            },
        );
        tab.root = SplitNode::leaf(new_id);
        tab.focused_pane = new_id;
        tab.maximized_pane = None;
        Some((old_id, new_id))
    }

    /// Returns `(tab_id, pane_id)` of any open `PaneKind::Automations` pane across tabs.
    pub fn find_automations_pane(&self) -> Option<(TabId, PaneId)> {
        if let Some(tab) = self.active_tab()
            && let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Automations))
        {
            return Some((tab.id, pid));
        }
        for tab in &self.tabs {
            if let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Automations))
            {
                return Some((tab.id, pid));
            }
        }
        None
    }

    /// Opens Automations & Workflows full-page in the active tab (maximizing it over active splits
    /// so closing it restores all workspace panes cleanly). Returns `(pane_id, created_new)`.
    pub fn open_automations_pane(&mut self, axis: SplitAxis) -> Option<(PaneId, bool)> {
        if let Some((tab_id, existing_id)) = self.find_automations_pane() {
            self.select_tab(tab_id);
            if let Some(tab) = self.active_tab_mut() {
                tab.focused_pane = existing_id;
                if tab.panes.len() > 1 {
                    tab.maximized_pane = Some(existing_id);
                }
            }
            return Some((existing_id, false));
        }
        let tab = self.active_tab_mut()?;
        let cwd = tab.focused_cwd();
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd,
                    title: Some("Automations".to_string()),
                    kind: PaneKind::Automations,
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = Some(new_pane);
            Some((new_pane, true))
        } else {
            None
        }
    }

    /// Replaces the active tab's sole Terminal pane in-place with an Automations pane.
    pub fn replace_single_pane_with_automations(&mut self) -> Option<(PaneId, PaneId)> {
        let tab = self.active_tab_mut()?;
        if tab.root.pane_count() != 1 {
            return None;
        }
        let old_id = tab.root.pane_ids().into_iter().next()?;
        if !matches!(tab.panes.get(&old_id)?.kind, PaneKind::Terminal) {
            return None;
        }
        let cwd = tab.focused_cwd();
        let new_id = PaneId::new();
        tab.panes.remove(&old_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd,
                title: Some("Automations".to_string()),
                kind: PaneKind::Automations,
            },
        );
        tab.root = SplitNode::leaf(new_id);
        tab.focused_pane = new_id;
        tab.maximized_pane = None;
        Some((old_id, new_id))
    }

    /// Opens a visual Agent pane for `agent` inside the active tab (splitting beside the
    /// focused pane).
    pub fn open_agent_pane(
        &mut self,
        axis: SplitAxis,
        agent: AgentKind,
        session_id: Option<String>,
    ) -> Option<(PaneId, PathBuf)> {
        let tab = self.active_tab_mut()?;
        let cwd = tab.focused_cwd();
        let new_pane = PaneId::new();
        if tab.root.split_pane(tab.focused_pane, axis, new_pane) {
            tab.panes.insert(
                new_pane,
                PaneInfo {
                    id: new_pane,
                    cwd: cwd.clone(),
                    title: Some(agent.pane_title().to_string()),
                    kind: PaneKind::Agent { agent, session_id },
                },
            );
            tab.focused_pane = new_pane;
            tab.maximized_pane = None;
            Some((new_pane, cwd))
        } else {
            None
        }
    }

    /// Replaces `pane_id` in-place with an `Agent` pane (preserving position & cwd) for
    /// seamless CLI ⇄ visual switching. Returns `(new_pane_id, cwd)`.
    pub fn convert_pane_to_agent(
        &mut self,
        pane_id: PaneId,
        agent: AgentKind,
        session_id: Option<String>,
    ) -> Option<(PaneId, PathBuf)> {
        let tab = self.tabs.iter_mut().find(|t| t.panes.contains_key(&pane_id))?;
        let cwd = tab.panes.get(&pane_id)?.cwd.clone();
        let new_id = PaneId::new();
        if !tab.root.replace_pane_id(pane_id, new_id) {
            return None;
        }
        tab.panes.remove(&pane_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd: cwd.clone(),
                title: Some(agent.pane_title().to_string()),
                kind: PaneKind::Agent { agent, session_id },
            },
        );
        if tab.focused_pane == pane_id {
            tab.focused_pane = new_id;
        }
        if tab.maximized_pane == Some(pane_id) {
            tab.maximized_pane = Some(new_id);
        }
        Some((new_id, cwd))
    }

    /// Replaces `pane_id` in-place with a `Terminal` pane (preserving position & cwd) for
    /// seamless Visual → CLI handoff. Returns `(new_pane_id, cwd)`.
    /// Opens (or focuses an existing) `PaneKind::DiffReview` pane in the active tab,
    /// splitting beside the focused pane when none exists yet.
    pub fn open_diff_review_pane(
        &mut self,
        axis: SplitAxis,
        repo_root: PathBuf,
        focus_path: Option<String>,
        agent_pane_id: Option<PaneId>,
    ) -> Option<PaneId> {
        let tab = self.active_tab_mut()?;
        if let Some((&existing_id, info)) = tab
            .panes
            .iter_mut()
            .find(|(_, info)| matches!(info.kind, PaneKind::DiffReview { .. }))
        {
            info.cwd = repo_root.clone();
            info.kind = PaneKind::DiffReview {
                repo_root,
                focus_path,
                agent_pane_id,
            };
            tab.focused_pane = existing_id;
            return Some(existing_id);
        }
        let target = tab.focused_pane;
        let new_id = PaneId::new();
        if !tab.root.split_pane(target, axis, new_id) {
            return None;
        }
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd: repo_root.clone(),
                title: None,
                kind: PaneKind::DiffReview {
                    repo_root,
                    focus_path,
                    agent_pane_id,
                },
            },
        );
        tab.focused_pane = new_id;
        Some(new_id)
    }

    pub fn convert_pane_to_terminal(&mut self, pane_id: PaneId) -> Option<(PaneId, PathBuf)> {
        let tab = self.tabs.iter_mut().find(|t| t.panes.contains_key(&pane_id))?;
        let (cwd, cli_title) = {
            let info = tab.panes.get(&pane_id)?;
            let label = match &info.kind {
                PaneKind::Agent { agent, .. } => agent.cli_binary_name().to_string(),
                _ => "terminal".to_string(),
            };
            (info.cwd.clone(), label)
        };
        let new_id = PaneId::new();
        if !tab.root.replace_pane_id(pane_id, new_id) {
            return None;
        }
        tab.panes.remove(&pane_id);
        tab.panes.insert(
            new_id,
            PaneInfo {
                id: new_id,
                cwd: cwd.clone(),
                title: Some(cli_title),
                kind: PaneKind::Terminal,
            },
        );
        if tab.focused_pane == pane_id {
            tab.focused_pane = new_id;
        }
        if tab.maximized_pane == Some(pane_id) {
            tab.maximized_pane = Some(new_id);
        }
        Some((new_id, cwd))
    }

    /// Updates the stored `session_id` on an `Agent` pane so session restore & CLI toggle preserve it.
    pub fn update_agent_session_id(&mut self, pane_id: PaneId, session_id: Option<String>) {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id)
                && let PaneKind::Agent {
                    session_id: ref mut slot,
                    ..
                } = info.kind
            {
                *slot = session_id;
                return;
            }
        }
    }

    /// Updates the active coding agent backend on an `Agent` pane (when switching agents in-pane).
    pub fn update_agent_kind(&mut self, pane_id: PaneId, next_agent: AgentKind) {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id)
                && let PaneKind::Agent {
                    ref mut agent,
                    ref mut session_id,
                } = info.kind
            {
                *agent = next_agent;
                *session_id = None;
                info.title = Some(next_agent.pane_title().to_string());
                return;
            }
        }
    }

    /// Closes a pane; if it was the last pane in the tab, closes the tab cleanly.
    pub fn close_pane(&mut self, pane_id: PaneId) -> (Vec<PaneId>, Option<PaneId>) {
        let Some(tab_pos) = self.tabs.iter().position(|t| t.panes.contains_key(&pane_id)) else {
            return (Vec::new(), None);
        };
        let tab_id = self.tabs[tab_pos].id;
        match self.tabs[tab_pos].root.remove_pane_and_rebalance(pane_id) {
            RemoveResult::Removed => {
                let tab = &mut self.tabs[tab_pos];
                tab.panes.remove(&pane_id);
                if tab.focused_pane == pane_id
                    && let Some(fallback) = tab.root.pane_ids().into_iter().next()
                {
                    tab.focused_pane = fallback;
                }
                if tab.maximized_pane == Some(pane_id) {
                    tab.maximized_pane = None;
                }
                (vec![pane_id], None)
            }
            RemoveResult::RemovedRoot => self.close_tab(tab_id),
            RemoveResult::NotFound => (Vec::new(), None),
        }
    }

    /// Moves `source` onto `target` in the active tab using `zone` (swap in place for `Center`,
    /// or re-dock on `Left`/`Right`/`Top`/`Bottom`).
    pub fn move_pane_in_active_tab(
        &mut self,
        source: PaneId,
        target: PaneId,
        zone: PaneDropZone,
    ) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        if source == target || !tab.panes.contains_key(&source) || !tab.panes.contains_key(&target) {
            return false;
        }
        if tab.root.move_pane(source, target, zone) {
            tab.focused_pane = source;
            tab.maximized_pane = None;
            true
        } else {
            false
        }
    }

    /// Swaps the focused pane with its geometric neighbor in `dir`.
    pub fn swap_focused_with_neighbor(&mut self, dir: Direction) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        if tab.maximized_pane.is_some() || tab.panes.len() <= 1 {
            return false;
        }
        let bounds = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let Some(neighbor) = tab.root.find_neighbor(tab.focused_pane, dir, bounds, 4.0) else {
            return false;
        };
        tab.root.swap_panes(tab.focused_pane, neighbor)
    }

    /// Resets a split divider back to a balanced ratio.
    pub fn reset_split_ratio(&mut self, split_id: SplitId) -> bool {
        self.active_tab_mut()
            .is_some_and(|tab| tab.root.reset_ratio(split_id))
    }

    /// Rebalances all split dividers across the active tab.
    pub fn rebalance_active_tab(&mut self) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        if tab.panes.len() <= 1 {
            return false;
        }
        tab.root.rebalance_all();
        true
    }

    /// Reorders `source_tab` to the position currently occupied by `target_tab`.
    pub fn reorder_tab(&mut self, source_tab: TabId, target_tab: TabId) -> bool {
        if source_tab == target_tab {
            return false;
        }
        let Some(from_idx) = self.tabs.iter().position(|t| t.id == source_tab) else {
            return false;
        };
        let Some(to_idx) = self.tabs.iter().position(|t| t.id == target_tab) else {
            return false;
        };
        let tab = self.tabs.remove(from_idx);
        self.tabs.insert(to_idx, tab);
        true
    }

    pub fn rename_tab(&mut self, tab_id: TabId, title: Option<String>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };
        let normalized = title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if tab.custom_title == normalized {
            return false;
        }
        tab.custom_title = normalized;
        true
    }

    pub fn set_tab_color(&mut self, tab_id: TabId, color: Option<u8>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };
        let clamped = color.map(|c| c.min(7));
        if tab.color_tag == clamped {
            return false;
        }
        tab.color_tag = clamped;
        true
    }

    pub fn set_tab_group(&mut self, tab_id: TabId, group: Option<String>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };
        let normalized = group
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if tab.group == normalized {
            return false;
        }
        tab.group = normalized;
        true
    }

    pub fn existing_tab_groups(&self) -> Vec<String> {
        let mut out = Vec::new();
        for tab in &self.tabs {
            if let Some(g) = &tab.group
                && !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(g))
            {
                out.push(g.clone());
            }
        }
        out
    }

    pub fn create_tab_in_group(&mut self, cwd: PathBuf, group: Option<String>) -> (TabId, PaneId) {
        let (tid, pid) = self.create_tab(cwd);
        self.set_tab_group(tid, group);
        (tid, pid)
    }

    pub fn set_tab_base_folder(&mut self, tab_id: TabId, dir: PathBuf) -> Vec<PaneId> {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return Vec::new();
        };
        let mut terminal_panes = Vec::new();
        for (&pid, info) in &mut tab.panes {
            if matches!(info.kind, PaneKind::Terminal) {
                info.cwd = dir.clone();
                terminal_panes.push(pid);
            } else if matches!(
                info.kind,
                PaneKind::Settings
                    | PaneKind::UsageInsights
                    | PaneKind::Automations
                    | PaneKind::Agent { .. }
            ) {
                info.cwd = dir.clone();
            }
        }
        terminal_panes
    }

    pub fn move_tab_by(&mut self, tab_id: TabId, delta: isize) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        let target = (idx as isize + delta).clamp(0, (self.tabs.len() - 1) as isize) as usize;
        if target == idx {
            return false;
        }
        let tab = self.tabs.remove(idx);
        self.tabs.insert(target, tab);
        true
    }

    pub fn focus_pane(&mut self, pane_id: PaneId) -> bool {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.panes.contains_key(&pane_id)) {
            tab.focused_pane = pane_id;
            self.active_tab_id = tab.id;
            true
        } else {
            false
        }
    }

    pub fn focus_direction(&mut self, dir: Direction) -> Option<PaneId> {
        let tab = self.active_tab_mut()?;
        if tab.maximized_pane.is_some() {
            return Some(tab.focused_pane);
        }
        let bounds = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let next = tab.root.find_neighbor(tab.focused_pane, dir, bounds, 4.0)?;
        tab.focused_pane = next;
        Some(next)
    }

    pub fn toggle_maximize_focused(&mut self) -> Option<bool> {
        let tab = self.active_tab_mut()?;
        if tab.panes.len() <= 1 {
            tab.maximized_pane = None;
            return Some(false);
        }
        if tab.maximized_pane == Some(tab.focused_pane) {
            tab.maximized_pane = None;
            Some(false)
        } else {
            tab.maximized_pane = Some(tab.focused_pane);
            Some(true)
        }
    }

    pub fn set_split_ratio(&mut self, split_id: SplitId, ratio: f32) -> bool {
        self.active_tab_mut()
            .is_some_and(|tab| tab.root.set_ratio(split_id, ratio))
    }

    pub fn update_pane_cwd(&mut self, pane_id: PaneId, cwd: PathBuf) {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id) {
                info.cwd = cwd;
                return;
            }
        }
    }

    pub fn update_pane_title(&mut self, pane_id: PaneId, title: Option<String>) {
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id) {
                info.title = title;
                return;
            }
        }
    }

    /// Updates an `Agent` pane's displayed topic title from its live session.
    /// If the tab's `custom_title` is merely a generic agent placeholder (e.g. `"OMP Agent"`),
    /// clears `custom_title` when a real session topic arrives so the sidebar reflects what
    /// the session is actually about. User-chosen custom tab names are preserved untouched.
    pub fn update_agent_session_title(
        &mut self,
        pane_id: PaneId,
        title: Option<String>,
    ) -> bool {
        let clean = title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !crate::is_generic_agent_title(s))
            .map(str::to_string);
        for tab in &mut self.tabs {
            if let Some(info) = tab.panes.get_mut(&pane_id)
                && let PaneKind::Agent { agent, .. } = &info.kind
            {
                let next_pane_title = clean
                    .clone()
                    .or_else(|| Some(agent.pane_title().to_string()));
                let mut changed = false;
                if info.title != next_pane_title {
                    info.title = next_pane_title;
                    changed = true;
                }
                if clean.is_some()
                    && tab
                        .custom_title
                        .as_deref()
                        .is_some_and(crate::is_generic_agent_title)
                {
                    tab.custom_title = None;
                    changed = true;
                }
                return changed;
            }
        }
        false
    }

    /// Validates restored session data so every tab has a valid split tree, existing cwd,
    /// and valid `active_tab_id` / `focused_pane`.
    pub fn sanitize_restored(&mut self, fallback_cwd: &Path) {
        self.tabs.retain_mut(|tab| {
            let live_ids = tab.root.pane_ids();
            if live_ids.is_empty() {
                return false;
            }
            tab.panes.retain(|pid, info| {
                if !live_ids.contains(pid) {
                    return false;
                }
                if !info.cwd.is_dir() {
                    info.cwd = fallback_cwd.to_path_buf();
                }
                if let PaneKind::FilePreview { path } = &info.kind
                    && !path.is_file()
                {
                    info.kind = PaneKind::Terminal;
                }
                if let PaneKind::DiffReview { repo_root, .. } = &info.kind
                    && !repo_root.is_dir()
                {
                    info.kind = PaneKind::Terminal;
                }
                true
            });
            for pid in &live_ids {
                tab.panes.entry(*pid).or_insert_with(|| PaneInfo {
                    id: *pid,
                    cwd: fallback_cwd.to_path_buf(),
                    title: None,
                    kind: PaneKind::Terminal,
                });
            }
            if !tab.panes.contains_key(&tab.focused_pane) {
                tab.focused_pane = live_ids[0];
            }
            if let Some(max_id) = tab.maximized_pane
                && !tab.panes.contains_key(&max_id)
            {
                tab.maximized_pane = None;
            }
            true
        });

        if self.tabs.is_empty() {
            *self = Self::new(fallback_cwd.to_path_buf());
        } else if !self.tabs.iter().any(|t| t.id == self.active_tab_id) {
            self.active_tab_id = self.tabs[0].id;
        }
    }
}

pub fn default_session_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("session.json"))
}

pub fn save_session(path: &Path, workspace: &WorkspaceState) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create session dir {}", parent.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(workspace).context("failed to serialize session")?;
    fs::write(&tmp, json).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path)
        .with_context(|| format!("failed to move session into {}", path.display()))?;
    Ok(())
}

pub fn load_session(path: &Path, fallback_cwd: &Path) -> Result<Option<WorkspaceState>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read session {}", path.display()))?;
    let mut ws: WorkspaceState = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse session {}", path.display()))?;
    ws.sanitize_restored(fallback_cwd);
    Ok(Some(ws))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_splits_navigation_maximize_and_close_work() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        let first = ws.focused_pane_id().unwrap();
        let (second, _) = ws.split_focused(SplitAxis::Horizontal).unwrap();
        assert_eq!(ws.focused_pane_id(), Some(second));
        assert_eq!(ws.focus_direction(Direction::Left), Some(first));
        assert_eq!(ws.toggle_maximize_focused(), Some(true));
        assert_eq!(ws.toggle_maximize_focused(), Some(false));

        let (removed, spawned) = ws.close_pane(second);
        assert_eq!(removed, vec![second]);
        assert!(spawned.is_none());
        assert_eq!(ws.focused_pane_id(), Some(first));

        // Closing the final pane in the final tab creates a clean replacement pane.
        let (removed_last, spawned_fresh) = ws.close_pane(first);
        assert_eq!(removed_last, vec![first]);
        assert!(spawned_fresh.is_some());
        assert_eq!(ws.tabs.len(), 1);
    }

    #[test]
    fn workspace_pane_drag_move_swap_and_tab_reorder_work() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        let p1 = ws.focused_pane_id().unwrap();
        let (p2, _) = ws.split_focused(SplitAxis::Horizontal).unwrap();
        let (p3, _) = ws.split_focused(SplitAxis::Vertical).unwrap();

        assert!(ws.move_pane_in_active_tab(p3, p1, PaneDropZone::Left));
        assert_eq!(ws.focused_pane_id(), Some(p3));
        assert!(ws.move_pane_in_active_tab(p3, p2, PaneDropZone::Center));
        assert!(ws.swap_focused_with_neighbor(Direction::Left));
        assert!(ws.rebalance_active_tab());

        let t1 = ws.active_tab_id;
        let (t2, _) = ws.create_tab(PathBuf::from("/tmp"));
        let (t3, _) = ws.create_tab(PathBuf::from("/tmp"));
        assert!(ws.reorder_tab(t3, t1));
        assert_eq!(ws.tabs[0].id, t3);
        assert_eq!(ws.tabs[1].id, t1);
        assert_eq!(ws.tabs[2].id, t2);
    }

    #[test]
    fn create_tab_configured_and_rename_tab_group_preserve_focus() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        let initial_active = ws.active_tab_id;

        let (t1, p1) = ws.create_tab_configured(
            PathBuf::from("/tmp"),
            PaneKind::Agent {
                agent: crate::AgentKind::Omp,
                session_id: None,
            },
            Some("AIR-1590 · Ask Aira".to_string()),
            Some("Console V2".to_string()),
            Some(2),
            false,
        );
        let (t2, _) = ws.create_tab_configured(
            PathBuf::from("/tmp"),
            PaneKind::Agent {
                agent: crate::AgentKind::ClaudeCode,
                session_id: None,
            },
            Some("AIR-1927 · Portal Bots".to_string()),
            Some("Console V2".to_string()),
            None,
            false,
        );

        // Background creation must not yank active_tab_id.
        assert_eq!(ws.active_tab_id, initial_active);
        let tab1 = ws.tabs.iter().find(|t| t.id == t1).unwrap();
        assert_eq!(tab1.display_title(), "AIR-1590 · Ask Aira");
        assert_eq!(tab1.group.as_deref(), Some("Console V2"));
        assert_eq!(tab1.color_tag, Some(2));
        assert!(matches!(
            tab1.panes.get(&p1).unwrap().kind,
            PaneKind::Agent {
                agent: crate::AgentKind::Omp,
                ..
            }
        ));

        assert_eq!(ws.rename_tab_group("console v2", "Console V2 OKR"), 2);
        assert_eq!(
            ws.tabs.iter().find(|t| t.id == t1).unwrap().group.as_deref(),
            Some("Console V2 OKR")
        );
        assert_eq!(
            ws.tabs.iter().find(|t| t.id == t2).unwrap().group.as_deref(),
            Some("Console V2 OKR")
        );
    }

    #[test]
    fn agent_session_title_replaces_generic_label_but_preserves_custom_name() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        // 1. Default agent tab ("OMP Agent") takes on the session topic.
        let (t1, p1) = ws.create_tab_configured(
            PathBuf::from("/tmp"),
            PaneKind::Agent {
                agent: crate::AgentKind::Omp,
                session_id: None,
            },
            None,
            None,
            None,
            false,
        );
        assert_eq!(ws.tabs.iter().find(|t| t.id == t1).unwrap().display_title(), "OMP");
        assert!(ws.update_agent_session_title(p1, Some("Fix zoom shortcuts".into())));
        assert_eq!(
            ws.tabs.iter().find(|t| t.id == t1).unwrap().display_title(),
            "Fix zoom shortcuts"
        );
        // Resetting back to None restores the default agent pane title.
        assert!(ws.update_agent_session_title(p1, None));
        assert_eq!(
            ws.tabs.iter().find(|t| t.id == t1).unwrap().display_title(),
            "OMP Agent"
        );

        // 2. Generic custom_title ("OMP Agent") is replaced when a real session topic arrives.
        let (t2, p2) = ws.create_tab_configured(
            PathBuf::from("/tmp"),
            PaneKind::Agent {
                agent: crate::AgentKind::Omp,
                session_id: None,
            },
            Some("OMP Agent".into()),
            None,
            None,
            false,
        );
        assert!(ws.update_agent_session_title(p2, Some("Optimize battery drain".into())));
        let tab2 = ws.tabs.iter().find(|t| t.id == t2).unwrap();
        assert!(tab2.custom_title.is_none());
        assert_eq!(tab2.display_title(), "Optimize battery drain");

        // 3. Explicit user custom_title is NEVER clobbered.
        let (t3, p3) = ws.create_tab_configured(
            PathBuf::from("/tmp"),
            PaneKind::Agent {
                agent: crate::AgentKind::ClaudeCode,
                session_id: None,
            },
            Some("AIR-1590 · Ask Aira".into()),
            None,
            None,
            false,
        );
        assert!(ws.update_agent_session_title(p3, Some("Some first prompt".into())));
        let tab3 = ws.tabs.iter().find(|t| t.id == t3).unwrap();
        assert_eq!(tab3.custom_title.as_deref(), Some("AIR-1590 · Ask Aira"));
        assert_eq!(tab3.display_title(), "AIR-1590 · Ask Aira");
    }

    #[test]
    fn open_settings_pane_splits_side_by_side_without_maximizing() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        let term_pane = ws.focused_pane_id().unwrap();

        let (settings_pane, created) = ws.open_settings_pane(SplitAxis::Horizontal).unwrap();
        assert!(created);
        assert_ne!(settings_pane, term_pane);
        let tab = ws.active_tab().unwrap();
        assert_eq!(tab.panes.len(), 2);
        assert_eq!(tab.focused_pane, settings_pane);
        assert_eq!(tab.maximized_pane, None);
        assert!(matches!(
            tab.panes.get(&settings_pane).unwrap().kind,
            PaneKind::Settings
        ));

        // If another pane is maximized later, re-opening Settings clears maximized_pane
        // and focuses the existing Settings pane side-by-side.
        assert!(ws.focus_pane(term_pane));
        assert_eq!(ws.toggle_maximize_focused(), Some(true));
        assert_eq!(ws.active_tab().unwrap().maximized_pane, Some(term_pane));

        let (reopened_pane, created_again) = ws.open_settings_pane(SplitAxis::Horizontal).unwrap();
        assert!(!created_again);
        assert_eq!(reopened_pane, settings_pane);
        let tab = ws.active_tab().unwrap();
        assert_eq!(tab.focused_pane, settings_pane);
        assert_eq!(tab.maximized_pane, None);

        // Opening Settings on a tab with a previously maximized pane also clears maximized_pane.
        let (_, _) = ws.close_pane(settings_pane);
        let (term_pane_2, _) = ws.split_focused(SplitAxis::Vertical).unwrap();
        assert_eq!(ws.toggle_maximize_focused(), Some(true));
        assert_eq!(ws.active_tab().unwrap().maximized_pane, Some(term_pane_2));
        let (settings_pane_2, created_2) = ws.open_settings_pane(SplitAxis::Horizontal).unwrap();
        assert!(created_2);
        let tab = ws.active_tab().unwrap();
        assert_eq!(tab.focused_pane, settings_pane_2);
        assert_eq!(tab.maximized_pane, None);
    }

    #[test]
    fn open_browser_pane_in_tab_targets_background_tab_without_stealing_focus() {
        let mut ws = WorkspaceState::new(PathBuf::from("/tmp"));
        let tab_a = ws.active_tab_id;
        let pane_a = ws.focused_pane_id().unwrap();
        let (tab_b, pane_b) = ws.create_tab(PathBuf::from("/tmp"));
        // Active tab is now tab_b.
        assert_eq!(ws.active_tab_id, tab_b);

        // Background agent in tab_a opens a browser pane: must split tab_a, leave tab_b untouched.
        let (opened_tab, browser_pid) = ws
            .open_browser_pane_in_tab(
                Some(tab_a),
                Some(pane_a),
                "https://example.com".to_string(),
                SplitAxis::Horizontal,
            )
            .unwrap();
        assert_eq!(opened_tab, tab_a);
        assert_eq!(ws.active_tab_id, tab_b);
        assert_eq!(ws.tabs.iter().find(|t| t.id == tab_b).unwrap().panes.len(), 1);
        assert_eq!(ws.tabs.iter().find(|t| t.id == tab_b).unwrap().focused_pane, pane_b);
        assert_eq!(ws.find_tab_for_pane(browser_pid), Some(tab_a));
        assert_eq!(
            ws.find_browser_pane_in_tab(tab_a),
            Some((browser_pid, "https://example.com".to_string()))
        );
        assert_eq!(ws.find_browser_pane_in_tab(tab_b), None);
        assert_eq!(
            ws.find_browser_pane_url(browser_pid),
            Some((tab_a, "https://example.com".to_string()))
        );
    }
}
