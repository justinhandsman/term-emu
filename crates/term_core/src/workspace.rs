use crate::split_tree::{
    Direction, PaneDropZone, PaneId, Rect, RemoveResult, SplitAxis, SplitId, SplitNode,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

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
        if let PaneKind::FilePreview { path } = &self.kind {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty())
            {
                return name.to_string();
            }
            return path.display().to_string();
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
        }
    }

    pub fn focused_cwd(&self) -> PathBuf {
        self.panes
            .get(&self.focused_pane)
            .map(|p| p.cwd.clone())
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
    }

    pub fn display_title(&self) -> String {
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
        let cwd = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| tab.focused_cwd());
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
        let cwd = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| tab.focused_cwd());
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
}
