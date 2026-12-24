use crate::agent::{AgentBackend, AgentEffort, AgentMode};
use crate::kanban::{KanbanSyncConfig, KanbanTask};
use crate::split_tree::{
    Direction, PaneDropZone, PaneId, Rect, RemoveResult, SplitAxis, SplitId, SplitNode,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SpaceId(pub Uuid);

impl SpaceId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SpaceId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SpaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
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

impl fmt::Display for TabId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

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
        } else if dot_git.is_file() {
            // Git worktree or submodule: `.git` contains `gitdir: <path>`
            if let Ok(contents) = fs::read_to_string(&dot_git)
                && let Some(raw_path) = contents.trim().strip_prefix("gitdir:")
            {
                let gitdir = {
                    let p = PathBuf::from(raw_path.trim());
                    if p.is_absolute() {
                        p
                    } else {
                        current.join(p)
                    }
                };
                let branch = read_git_head_branch(&gitdir.join("HEAD"));
                return Some(SpaceGitContext {
                    repo_root: current.clone(),
                    worktree_path: Some(current),
                    branch,
                });
            }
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PaneDescriptor {
    Terminal {
        cwd: PathBuf,
        shell: Option<String>,
        command: Option<Vec<String>>,
    },
    Agent {
        cwd: PathBuf,
        #[serde(default)]
        backend: AgentBackend,
        #[serde(default)]
        mode: AgentMode,
        #[serde(default)]
        effort: AgentEffort,
        #[serde(default)]
        session_id: Option<String>,
    },
    DiffView {
        repo_root: PathBuf,
    },
    FileExplorer {
        root_dir: PathBuf,
    },
    Worktrees {
        repo_root: PathBuf,
    },
    Kanban {
        root_dir: PathBuf,
    },
    DesignStudio {
        root_dir: PathBuf,
    },
    Whiteboard {
        root_dir: PathBuf,
        #[serde(default)]
        file_path: Option<PathBuf>,
    },
    ApiClient {
        root_dir: PathBuf,
    },
    DbClient {
        root_dir: PathBuf,
        #[serde(default)]
        initial_path: Option<PathBuf>,
    },
    MarkdownEditor {
        root_dir: PathBuf,
    },
    Browser {
        root_dir: PathBuf,
        #[serde(default)]
        initial_url: Option<String>,
    },
    SourceControl {
        repo_root: PathBuf,
    },
    CodeEditor {
        root_dir: PathBuf,
        #[serde(default)]
        file_path: Option<PathBuf>,
        #[serde(default)]
        line: Option<usize>,
    },
    ProjectSearch {
        root_dir: PathBuf,
    },
    Inbox {
        root_dir: PathBuf,
    },
    Automations {
        root_dir: PathBuf,
    },
    SurfaceExtension {
        extension_id: String,
        root_dir: PathBuf,
    },
}

impl PaneDescriptor {
    pub fn terminal(cwd: PathBuf) -> Self {
        Self::Terminal {
            cwd,
            shell: None,
            command: None,
        }
    }

    pub fn agent(cwd: PathBuf, backend: AgentBackend) -> Self {
        Self::Agent {
            cwd,
            backend,
            mode: AgentMode::default(),
            effort: AgentEffort::default(),
            session_id: None,
        }
    }

    pub fn diff_view(repo_root: PathBuf) -> Self {
        Self::DiffView { repo_root }
    }

    pub fn file_explorer(root_dir: PathBuf) -> Self {
        Self::FileExplorer { root_dir }
    }

    pub fn worktrees(repo_root: PathBuf) -> Self {
        Self::Worktrees { repo_root }
    }

    pub fn kanban(root_dir: PathBuf) -> Self {
        Self::Kanban { root_dir }
    }

    pub fn design_studio(root_dir: PathBuf) -> Self {
        Self::DesignStudio { root_dir }
    }

    pub fn whiteboard(root_dir: PathBuf, file_path: Option<PathBuf>) -> Self {
        Self::Whiteboard {
            root_dir,
            file_path,
        }
    }

    pub fn api_client(root_dir: PathBuf) -> Self {
        Self::ApiClient { root_dir }
    }

    pub fn db_client(root_dir: PathBuf, initial_path: Option<PathBuf>) -> Self {
        Self::DbClient {
            root_dir,
            initial_path,
        }
    }

    pub fn markdown_editor(root_dir: PathBuf) -> Self {
        Self::MarkdownEditor { root_dir }
    }

    pub fn browser(root_dir: PathBuf, initial_url: Option<String>) -> Self {
        Self::Browser {
            root_dir,
            initial_url,
        }
    }

    pub fn source_control(repo_root: PathBuf) -> Self {
        Self::SourceControl { repo_root }
    }

    pub fn code_editor(
        root_dir: PathBuf,
        file_path: Option<PathBuf>,
        line: Option<usize>,
    ) -> Self {
        Self::CodeEditor {
            root_dir,
            file_path,
            line,
        }
    }

    pub fn project_search(root_dir: PathBuf) -> Self {
        Self::ProjectSearch { root_dir }
    }

    pub fn inbox(root_dir: PathBuf) -> Self {
        Self::Inbox { root_dir }
    }

    pub fn automations(root_dir: PathBuf) -> Self {
        Self::Automations { root_dir }
    }

    pub fn surface_extension(extension_id: impl Into<String>, root_dir: PathBuf) -> Self {
        Self::SurfaceExtension {
            extension_id: extension_id.into(),
            root_dir,
        }
    }

    pub fn cwd(&self) -> &Path {
        match self {
            PaneDescriptor::Terminal { cwd, .. } => cwd.as_path(),
            PaneDescriptor::Agent { cwd, .. } => cwd.as_path(),
            PaneDescriptor::DiffView { repo_root } => repo_root.as_path(),
            PaneDescriptor::FileExplorer { root_dir } => root_dir.as_path(),
            PaneDescriptor::Worktrees { repo_root } => repo_root.as_path(),
            PaneDescriptor::Kanban { root_dir } => root_dir.as_path(),
            PaneDescriptor::DesignStudio { root_dir } => root_dir.as_path(),
            PaneDescriptor::Whiteboard { root_dir, .. } => root_dir.as_path(),
            PaneDescriptor::ApiClient { root_dir } => root_dir.as_path(),
            PaneDescriptor::DbClient { root_dir, .. } => root_dir.as_path(),
            PaneDescriptor::MarkdownEditor { root_dir } => root_dir.as_path(),
            PaneDescriptor::Browser { root_dir, .. } => root_dir.as_path(),
            PaneDescriptor::SourceControl { repo_root } => repo_root.as_path(),
            PaneDescriptor::CodeEditor { root_dir, .. } => root_dir.as_path(),
            PaneDescriptor::ProjectSearch { root_dir } => root_dir.as_path(),
            PaneDescriptor::Inbox { root_dir } => root_dir.as_path(),
            PaneDescriptor::Automations { root_dir } => root_dir.as_path(),
            PaneDescriptor::SurfaceExtension { root_dir, .. } => root_dir.as_path(),
        }
    }

    pub fn set_cwd(&mut self, new_cwd: PathBuf) {
        match self {
            PaneDescriptor::Terminal { cwd, .. } => *cwd = new_cwd,
            PaneDescriptor::Agent { cwd, .. } => *cwd = new_cwd,
            PaneDescriptor::DiffView { repo_root } => *repo_root = new_cwd,
            PaneDescriptor::FileExplorer { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::Worktrees { repo_root } => *repo_root = new_cwd,
            PaneDescriptor::Kanban { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::DesignStudio { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::Whiteboard { root_dir, .. } => *root_dir = new_cwd,
            PaneDescriptor::ApiClient { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::DbClient { root_dir, .. } => *root_dir = new_cwd,
            PaneDescriptor::MarkdownEditor { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::Browser { root_dir, .. } => *root_dir = new_cwd,
            PaneDescriptor::SourceControl { repo_root } => *repo_root = new_cwd,
            PaneDescriptor::CodeEditor { root_dir, .. } => *root_dir = new_cwd,
            PaneDescriptor::ProjectSearch { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::Inbox { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::Automations { root_dir } => *root_dir = new_cwd,
            PaneDescriptor::SurfaceExtension { root_dir, .. } => *root_dir = new_cwd,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub custom_title: Option<String>,
    pub root: SplitNode,
    pub focused_pane_id: PaneId,
}

impl Tab {
    pub fn new(initial_pane: PaneId) -> Self {
        Self {
            id: TabId::new(),
            custom_title: None,
            root: SplitNode::leaf(initial_pane),
            focused_pane_id: initial_pane,
        }
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        self.root.pane_ids()
    }

    pub fn contains_pane(&self, pane_id: PaneId) -> bool {
        self.root.contains_pane(pane_id)
    }

    pub fn split_focused(&mut self, axis: SplitAxis, new_pane: PaneId) -> bool {
        if self.root.split_pane(self.focused_pane_id, axis, new_pane) {
            self.focused_pane_id = new_pane;
            true
        } else {
            false
        }
    }

    pub fn remove_pane(&mut self, pane_id: PaneId) -> RemoveResult {
        let res = self.root.remove_pane(pane_id);
        if res == RemoveResult::Removed && self.focused_pane_id == pane_id {
            self.focused_pane_id = self.root.first_pane();
        }
        res
    }

    pub fn remove_pane_and_rebalance(&mut self, pane_id: PaneId) -> RemoveResult {
        let res = self.root.remove_pane_and_rebalance(pane_id);
        if res == RemoveResult::Removed && self.focused_pane_id == pane_id {
            self.focused_pane_id = self.root.first_pane();
        }
        res
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    pub root_dir: PathBuf,
    pub color: Option<u32>,
    pub collapsed: bool,
    pub git: Option<SpaceGitContext>,
    pub tabs: Vec<Tab>,
    pub active_tab_id: Option<TabId>,
    #[serde(default)]
    pub tasks: Vec<KanbanTask>,
    #[serde(default)]
    pub kanban_sync: KanbanSyncConfig,
}

impl Space {
    pub fn new(name: impl Into<String>, root_dir: PathBuf, color: Option<u32>) -> Self {
        let git = detect_git_context(&root_dir);
        Self {
            id: SpaceId::new(),
            name: name.into(),
            root_dir,
            color,
            collapsed: false,
            git,
            tabs: Vec::new(),
            active_tab_id: None,
            tasks: Vec::new(),
            kanban_sync: KanbanSyncConfig::default(),
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active_tab_id
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .or_else(|| self.tabs.first())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let active_id = self.active_tab_id;
        if let Some(id) = active_id
            && let Some(pos) = self.tabs.iter().position(|t| t.id == id)
        {
            return self.tabs.get_mut(pos);
        }
        self.tabs.first_mut()
    }

    pub fn refresh_git_context(&mut self) {
        self.git = detect_git_context(&self.root_dir);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceModel {
    pub spaces: Vec<Space>,
    pub active_space_id: SpaceId,
    pub panes: HashMap<PaneId, PaneDescriptor>,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
}

/// Result of closing a pane or tab: `(removed_pane_ids, optional_replacement_tab_and_pane)`.
pub type CloseOutcome = (Vec<PaneId>, Option<(TabId, PaneId)>);

#[derive(Debug, Clone)]
pub struct FilteredSpace {
    pub space_id: SpaceId,
    pub matching_tabs: Vec<TabId>,
    pub force_expanded: bool,
}

impl WorkspaceModel {
    pub fn new_default(root_dir: PathBuf) -> Self {
        let space_name = root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Default")
            .to_string();

        let pane_id = PaneId::new();
        let tab = Tab::new(pane_id);
        let tab_id = tab.id;

        let mut space = Space::new(space_name, root_dir.clone(), None);
        space.tabs.push(tab);
        space.active_tab_id = Some(tab_id);
        let space_id = space.id;

        let mut panes = HashMap::new();
        panes.insert(pane_id, PaneDescriptor::terminal(root_dir));

        Self {
            spaces: vec![space],
            active_space_id: space_id,
            panes,
            sidebar_visible: true,
            sidebar_width: 220.0,
        }
    }

    pub fn active_space(&self) -> Option<&Space> {
        self.spaces
            .iter()
            .find(|s| s.id == self.active_space_id)
            .or_else(|| self.spaces.first())
    }

    pub fn active_space_mut(&mut self) -> Option<&mut Space> {
        let active = self.active_space_id;
        if let Some(pos) = self.spaces.iter().position(|s| s.id == active) {
            return self.spaces.get_mut(pos);
        }
        self.spaces.first_mut()
    }

    pub fn space(&self, id: SpaceId) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == id)
    }

    pub fn space_mut(&mut self, id: SpaceId) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|s| s.id == id)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active_space().and_then(|s| s.active_tab())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.active_space_mut().and_then(|s| s.active_tab_mut())
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.active_tab().map(|t| t.focused_pane_id)
    }

    pub fn focused_pane_cwd(&self) -> PathBuf {
        self.focused_pane_id()
            .and_then(|id| self.panes.get(&id))
            .map(|p| p.cwd().to_path_buf())
            .or_else(|| self.active_space().map(|s| s.root_dir.clone()))
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
    }

    pub fn create_space(
        &mut self,
        name: impl Into<String>,
        root_dir: PathBuf,
        color: Option<u32>,
    ) -> (SpaceId, TabId, PaneId) {
        let pane_id = PaneId::new();
        let tab = Tab::new(pane_id);
        let tab_id = tab.id;

        let mut space = Space::new(name, root_dir.clone(), color);
        space.tabs.push(tab);
        space.active_tab_id = Some(tab_id);
        let space_id = space.id;

        self.panes.insert(pane_id, PaneDescriptor::terminal(root_dir));
        self.spaces.push(space);
        self.active_space_id = space_id;
        (space_id, tab_id, pane_id)
    }

    pub fn rename_space(&mut self, space_id: SpaceId, new_name: String) -> bool {
        if let Some(space) = self.space_mut(space_id) {
            let trimmed = new_name.trim();
            if !trimmed.is_empty() {
                space.name = trimmed.to_string();
                return true;
            }
        }
        false
    }

    pub fn update_space_dir(&mut self, space_id: SpaceId, new_dir: PathBuf) -> bool {
        if let Some(space) = self.space_mut(space_id) {
            space.root_dir = new_dir;
            space.refresh_git_context();
            return true;
        }
        false
    }

    /// Deletes a Space if more than one Space exists. Returns all removed `PaneId`s so the UI can drop their PTYs.
    pub fn delete_space(&mut self, space_id: SpaceId) -> Option<Vec<PaneId>> {
        if self.spaces.len() <= 1 {
            return None;
        }
        let idx = self.spaces.iter().position(|s| s.id == space_id)?;
        let removed = self.spaces.remove(idx);
        let mut removed_panes = Vec::new();
        for tab in removed.tabs {
            for pid in tab.pane_ids() {
                self.panes.remove(&pid);
                removed_panes.push(pid);
            }
        }
        if self.active_space_id == space_id {
            let fallback_idx = idx.min(self.spaces.len().saturating_sub(1));
            self.active_space_id = self.spaces[fallback_idx].id;
        }
        Some(removed_panes)
    }

    pub fn toggle_space_collapsed(&mut self, space_id: SpaceId) -> bool {
        if let Some(space) = self.space_mut(space_id) {
            space.collapsed = !space.collapsed;
            return true;
        }
        false
    }

    pub fn select_space(&mut self, space_id: SpaceId) -> bool {
        if let Some(space) = self.space_mut(space_id) {
            space.collapsed = false;
            self.active_space_id = space_id;
            true
        } else {
            false
        }
    }

    pub fn cycle_space(&mut self, delta: isize) -> Option<SpaceId> {
        if self.spaces.len() <= 1 {
            return None;
        }
        let idx = self
            .spaces
            .iter()
            .position(|s| s.id == self.active_space_id)
            .unwrap_or(0) as isize;
        let len = self.spaces.len() as isize;
        let next = ((idx + delta).rem_euclid(len)) as usize;
        let next_id = self.spaces[next].id;
        self.select_space(next_id);
        Some(next_id)
    }

    pub fn create_tab(
        &mut self,
        space_id: SpaceId,
        cwd: Option<PathBuf>,
    ) -> Option<(TabId, PaneId)> {
        let space_root = self.space(space_id)?.root_dir.clone();
        let resolved_cwd = cwd.unwrap_or(space_root);
        self.create_tab_with_pane(space_id, PaneDescriptor::terminal(resolved_cwd))
    }

    pub fn create_tab_with_pane(
        &mut self,
        space_id: SpaceId,
        descriptor: PaneDescriptor,
    ) -> Option<(TabId, PaneId)> {
        let pane_id = PaneId::new();
        let tab = Tab::new(pane_id);
        let tab_id = tab.id;

        self.panes.insert(pane_id, descriptor);
        let space = self.space_mut(space_id)?;
        space.collapsed = false;
        space.tabs.push(tab);
        space.active_tab_id = Some(tab_id);
        self.active_space_id = space_id;
        Some((tab_id, pane_id))
    }

    /// Closes a tab and returns the removed `PaneId`s. When the last tab in a Space is closed,
    /// the Space enters the clean no-pane state (`tabs.is_empty()`, `active_tab_id = None`).
    pub fn close_tab(&mut self, space_id: SpaceId, tab_id: TabId) -> Option<CloseOutcome> {
        let space = self.space_mut(space_id)?;
        let idx = space.tabs.iter().position(|t| t.id == tab_id)?;
        let removed = space.tabs.remove(idx);

        let mut removed_panes = Vec::new();
        for pid in removed.pane_ids() {
            self.panes.remove(&pid);
            removed_panes.push(pid);
        }

        let space = self.space_mut(space_id)?;
        if space.tabs.is_empty() {
            space.active_tab_id = None;
        } else if space.active_tab_id == Some(tab_id) {
            let fallback = idx.min(space.tabs.len() - 1);
            space.active_tab_id = Some(space.tabs[fallback].id);
        }

        Some((removed_panes, None))
    }

    pub fn select_tab(&mut self, space_id: SpaceId, tab_id: TabId) -> bool {
        if let Some(space) = self.space_mut(space_id)
            && space.tabs.iter().any(|t| t.id == tab_id)
        {
            space.collapsed = false;
            space.active_tab_id = Some(tab_id);
            self.active_space_id = space_id;
            return true;
        }
        false
    }

    /// Selects a tab by 1-based index (`⌘1..9`) within the active Space.
    pub fn select_tab_by_index(&mut self, one_based_index: usize) -> Option<TabId> {
        if one_based_index == 0 {
            return None;
        }
        let space = self.active_space_mut()?;
        let tab_id = space.tabs.get(one_based_index - 1)?.id;
        space.active_tab_id = Some(tab_id);
        Some(tab_id)
    }

    pub fn rename_tab(&mut self, tab_id: TabId, custom_title: Option<String>) -> bool {
        let cleaned = custom_title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        for space in &mut self.spaces {
            if let Some(tab) = space.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.custom_title = cleaned;
                return true;
            }
        }
        false
    }

    pub fn split_active_pane(
        &mut self,
        axis: SplitAxis,
        cwd: Option<PathBuf>,
    ) -> Option<PaneId> {
        let resolved_cwd = cwd.unwrap_or_else(|| self.focused_pane_cwd());
        self.split_active_pane_with(axis, PaneDescriptor::terminal(resolved_cwd))
    }

    pub fn split_active_pane_with(
        &mut self,
        axis: SplitAxis,
        descriptor: PaneDescriptor,
    ) -> Option<PaneId> {
        if self.active_tab().is_none() {
            let space_id = self.active_space_id;
            return self
                .create_tab_with_pane(space_id, descriptor)
                .map(|(_, pane_id)| pane_id);
        }
        let new_pane = PaneId::new();
        let tab = self.active_tab_mut()?;
        if tab.split_focused(axis, new_pane) {
            self.panes.insert(new_pane, descriptor);
            Some(new_pane)
        } else {
            None
        }
    }

    /// Splits a specific `tab_id` inside `space_id` (optionally anchored at `anchor_pane_id`)
    /// with `descriptor` without changing `active_space_id` or `active_tab_id`.
    pub fn split_pane_in_tab_with(
        &mut self,
        space_id: SpaceId,
        tab_id: TabId,
        anchor_pane_id: Option<PaneId>,
        axis: SplitAxis,
        descriptor: PaneDescriptor,
    ) -> Option<PaneId> {
        let new_pane = PaneId::new();
        let space = self.space_mut(space_id)?;
        let tab = space.tabs.iter_mut().find(|t| t.id == tab_id)?;
        let target = anchor_pane_id
            .filter(|pid| tab.contains_pane(*pid))
            .unwrap_or(tab.focused_pane_id);
        if tab.root.split_pane(target, axis, new_pane) {
            self.panes.insert(new_pane, descriptor);
            Some(new_pane)
        } else {
            None
        }
    }

    /// Adds a pane to the right edge of the active tab's root split tree with `main_ratio`
    /// allocated to the existing tree, leaving nested splits undisturbed.
    /// If the active Space has no tab yet, creates a new tab with `desc`.
    pub fn split_root_right_with(
        &mut self,
        desc: PaneDescriptor,
        main_ratio: f32,
    ) -> Option<PaneId> {
        if self.active_tab().is_none() {
            let space_id = self.active_space()?.id;
            return self
                .create_tab_with_pane(space_id, desc)
                .map(|(_, pane_id)| pane_id);
        }
        let new_pane = PaneId::new();
        let tab = self.active_tab_mut()?;
        tab.root
            .split_root_with_ratio(SplitAxis::Horizontal, new_pane, main_ratio, false);
        tab.focused_pane_id = new_pane;
        self.panes.insert(new_pane, desc);
        Some(new_pane)
    }

    /// Replaces `pane_id` in place with a fresh `PaneId` backed by `new_desc`, preserving
    /// split ratios and geometry, updating `focused_pane_id` when applicable, and removing
    /// the old descriptor cleanly.
    pub fn replace_pane_descriptor(
        &mut self,
        pane_id: PaneId,
        new_desc: PaneDescriptor,
    ) -> Option<PaneId> {
        let (space_id, tab_id) = self.find_pane_location(pane_id)?;
        let new_pane_id = PaneId::new();
        let space = self.space_mut(space_id)?;
        let tab = space.tabs.iter_mut().find(|t| t.id == tab_id)?;
        if !tab.root.replace_pane(pane_id, new_pane_id) {
            return None;
        }
        if tab.focused_pane_id == pane_id {
            tab.focused_pane_id = new_pane_id;
        }
        self.panes.remove(&pane_id);
        self.panes.insert(new_pane_id, new_desc);
        Some(new_pane_id)
    }

    /// Closes a single pane; if it was the last pane in its tab, closes the tab.
    pub fn close_pane(&mut self, pane_id: PaneId) -> Option<CloseOutcome> {
        let (space_id, tab_id) = self.find_pane_location(pane_id)?;
        let is_last_pane = self
            .space(space_id)?
            .tabs
            .iter()
            .find(|t| t.id == tab_id)?
            .root
            .pane_count()
            == 1;

        if is_last_pane {
            self.close_tab(space_id, tab_id)
        } else {
            let space = self.space_mut(space_id)?;
            let tab = space.tabs.iter_mut().find(|t| t.id == tab_id)?;
            match tab.remove_pane_and_rebalance(pane_id) {
                RemoveResult::Removed => {
                    self.panes.remove(&pane_id);
                    Some((vec![pane_id], None))
                }
                RemoveResult::RemovedRoot => self.close_tab(space_id, tab_id),
                RemoveResult::NotFound => None,
            }
        }
    }

    pub fn focus_pane(&mut self, pane_id: PaneId) -> bool {
        let Some((space_id, tab_id)) = self.find_pane_location(pane_id) else {
            return false;
        };
        if let Some(space) = self.space_mut(space_id) {
            space.collapsed = false;
            space.active_tab_id = Some(tab_id);
            if let Some(tab) = space.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.focused_pane_id = pane_id;
            }
            self.active_space_id = space_id;
            return true;
        }
        false
    }

    pub fn focus_pane_direction(
        &mut self,
        direction: Direction,
        bounds: Rect,
        gutter: f32,
    ) -> Option<PaneId> {
        let tab = self.active_tab_mut()?;
        let neighbor = tab
            .root
            .find_neighbor(tab.focused_pane_id, direction, bounds, gutter)?;
        tab.focused_pane_id = neighbor;
        Some(neighbor)
    }

    pub fn move_pane_in_active_tab(
        &mut self,
        source: PaneId,
        target: PaneId,
        zone: PaneDropZone,
    ) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        if tab.root.move_pane(source, target, zone) {
            tab.focused_pane_id = source;
            true
        } else {
            false
        }
    }

    pub fn swap_focused_pane_direction(
        &mut self,
        direction: Direction,
        bounds: Rect,
        gutter: f32,
    ) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        let focused = tab.focused_pane_id;
        let Some(neighbor) = tab.root.find_neighbor(focused, direction, bounds, gutter) else {
            return false;
        };
        tab.root.swap_panes(focused, neighbor)
    }

    pub fn set_split_ratio(&mut self, split_id: SplitId, ratio: f32) -> bool {
        if let Some(tab) = self.active_tab_mut() {
            tab.root.set_ratio(split_id, ratio)
        } else {
            false
        }
    }

    pub fn reset_split_ratio(&mut self, split_id: SplitId) -> bool {
        if let Some(tab) = self.active_tab_mut() {
            tab.root.reset_ratio(split_id)
        } else {
            false
        }
    }

    pub fn update_pane_cwd(&mut self, pane_id: PaneId, cwd: PathBuf) {
        if let Some(desc) = self.panes.get_mut(&pane_id) {
            desc.set_cwd(cwd);
        }
    }

    pub fn find_pane_location(&self, pane_id: PaneId) -> Option<(SpaceId, TabId)> {
        for space in &self.spaces {
            for tab in &space.tabs {
                if tab.contains_pane(pane_id) {
                    return Some((space.id, tab.id));
                }
            }
        }
        None
    }

    pub fn all_pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        for space in &self.spaces {
            for tab in &space.tabs {
                out.extend(tab.pane_ids());
            }
        }
        out
    }

    /// Filters Spaces and Tabs for the bottom `Filter tabs` search box.
    /// `live_titles` maps `PaneId -> live OSC title`.
    pub fn filter_spaces(
        &self,
        query: &str,
        live_titles: &HashMap<PaneId, String>,
    ) -> Vec<FilteredSpace> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self
                .spaces
                .iter()
                .map(|s| FilteredSpace {
                    space_id: s.id,
                    matching_tabs: s.tabs.iter().map(|t| t.id).collect(),
                    force_expanded: false,
                })
                .collect();
        }

        let mut results = Vec::new();
        for space in &self.spaces {
            let space_matches = space.name.to_lowercase().contains(&q);
            let mut matching_tabs = Vec::new();
            for tab in &space.tabs {
                if space_matches {
                    matching_tabs.push(tab.id);
                    continue;
                }
                let custom_match = tab
                    .custom_title
                    .as_deref()
                    .is_some_and(|t| t.to_lowercase().contains(&q));
                let live_match = tab.pane_ids().into_iter().any(|pid| {
                    live_titles
                        .get(&pid)
                        .is_some_and(|t| t.to_lowercase().contains(&q))
                });
                if custom_match || live_match {
                    matching_tabs.push(tab.id);
                }
            }
            if space_matches || !matching_tabs.is_empty() {
                results.push(FilteredSpace {
                    space_id: space.id,
                    matching_tabs,
                    force_expanded: true,
                });
            }
        }
        results
    }

    /// Reconciles loaded workspace state after deserialization so invariants always hold.
    pub fn sanitize(&mut self) {
        if self.spaces.is_empty() {
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
            *self = Self::new_default(home);
            return;
        }
        self.sidebar_width = self.sidebar_width.clamp(160.0, 360.0);

        for space in &mut self.spaces {
            space.refresh_git_context();
            if space.tabs.is_empty() {
                let pane_id = PaneId::new();
                let tab = Tab::new(pane_id);
                space.active_tab_id = Some(tab.id);
                space.tabs.push(tab);
                self.panes
                    .insert(pane_id, PaneDescriptor::terminal(space.root_dir.clone()));
            } else {
                for tab in &mut space.tabs {
                    for pid in tab.pane_ids() {
                        self.panes
                            .entry(pid)
                            .or_insert_with(|| PaneDescriptor::terminal(space.root_dir.clone()));
                    }
                    if !tab.contains_pane(tab.focused_pane_id) {
                        tab.focused_pane_id = tab.root.first_pane();
                    }
                }
                if space
                    .active_tab_id
                    .is_none_or(|id| !space.tabs.iter().any(|t| t.id == id))
                {
                    space.active_tab_id = space.tabs.first().map(|t| t.id);
                }
            }
        }

        for space in &mut self.spaces {
            for task in &mut space.tasks {
                if let Some(pid) = task.linked_pane_id
                    && !self.panes.contains_key(&pid)
                {
                    task.linked_pane_id = None;
                }
            }
        }

        if !self.spaces.iter().any(|s| s.id == self.active_space_id) {
            self.active_space_id = self.spaces[0].id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_clears_stale_task_linked_pane_ids_and_keeps_live_ones() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/tmp"));
        let live_pane = model.focused_pane_id().expect("initial pane");
        let stale_pane = PaneId::new();

        let mut live_task = KanbanTask::new("Live linked", "");
        live_task.linked_pane_id = Some(live_pane);
        let mut stale_task = KanbanTask::new("Stale linked", "");
        stale_task.linked_pane_id = Some(stale_pane);

        model.spaces[0].tasks = vec![live_task, stale_task];
        model.sanitize();

        assert_eq!(model.spaces[0].tasks[0].linked_pane_id, Some(live_pane));
        assert_eq!(model.spaces[0].tasks[1].linked_pane_id, None);
    }

    #[test]
    fn split_pane_in_tab_with_targets_background_tab_without_switching_active_tab() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/tmp"));
        let space_id = model.active_space_id;
        let tab1_id = model.active_tab().expect("tab1").id;
        let tab1_pane = model.focused_pane_id().expect("tab1 pane");

        let (tab2_id, tab2_pane) = model
            .create_tab_with_pane(space_id, PaneDescriptor::terminal(PathBuf::from("/tmp")))
            .expect("tab2");
        assert_eq!(model.active_tab().map(|t| t.id), Some(tab2_id));

        let new_browser = model
            .split_pane_in_tab_with(
                space_id,
                tab1_id,
                Some(tab1_pane),
                SplitAxis::Horizontal,
                PaneDescriptor::browser(
                    PathBuf::from("/tmp"),
                    Some("http://localhost:3000".to_string()),
                ),
            )
            .expect("split tab1");

        // Active tab remains tab2; new browser lives strictly inside tab1
        assert_eq!(model.active_tab().map(|t| t.id), Some(tab2_id));
        assert_eq!(model.find_pane_location(new_browser), Some((space_id, tab1_id)));
        assert_eq!(model.find_pane_location(tab2_pane), Some((space_id, tab2_id)));
        let tab1_panes = model
            .space(space_id)
            .unwrap()
            .tabs
            .iter()
            .find(|t| t.id == tab1_id)
            .unwrap()
            .pane_ids();
        assert_eq!(tab1_panes, vec![tab1_pane, new_browser]);
    }
}
