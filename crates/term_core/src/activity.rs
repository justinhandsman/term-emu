use crate::split_tree::PaneId;
use crate::workspace::{Space, SpaceId, Tab, TabId};
use std::collections::{HashMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const DEFAULT_IDLE_TIMEOUT_MS: u64 = 1500;
const MAX_NOTIFICATIONS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityState {
    Idle,
    Working,
    NeedsAttention {
        message: String,
        timestamp_ms: u64,
    },
    Exited(Option<i32>),
}

impl ActivityState {
    pub fn priority(&self) -> u8 {
        match self {
            ActivityState::NeedsAttention { .. } => 3,
            ActivityState::Working => 2,
            ActivityState::Exited(_) => 1,
            ActivityState::Idle => 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttentionEvent {
    pub id: Uuid,
    pub pane_id: PaneId,
    pub space_id: Option<SpaceId>,
    pub tab_id: Option<TabId>,
    pub title: Option<String>,
    pub message: String,
    pub timestamp_ms: u64,
    pub read: bool,
}

#[derive(Debug, Clone)]
struct PaneActivityRecord {
    state: ActivityState,
    last_output_ms: u64,
}

impl Default for PaneActivityRecord {
    fn default() -> Self {
        Self {
            state: ActivityState::Idle,
            last_output_ms: 0,
        }
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Default)]
pub struct ActivityTracker {
    panes: HashMap<PaneId, PaneActivityRecord>,
    notifications: VecDeque<AttentionEvent>,
}

impl ActivityTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_pane(&mut self, pane_id: PaneId) {
        self.panes.entry(pane_id).or_default();
    }

    pub fn remove_pane(&mut self, pane_id: PaneId) {
        self.panes.remove(&pane_id);
    }

    /// Marks PTY output activity for `pane_id`. Transitions `Idle -> Working`,
    /// while preserving `NeedsAttention` until the user focuses the pane.
    pub fn mark_output(&mut self, pane_id: PaneId, now_ms: u64) -> bool {
        let rec = self.panes.entry(pane_id).or_default();
        rec.last_output_ms = now_ms;
        match rec.state {
            ActivityState::Idle => {
                rec.state = ActivityState::Working;
                true
            }
            ActivityState::Working
            | ActivityState::NeedsAttention { .. }
            | ActivityState::Exited(_) => false,
        }
    }

    /// Transitions any `Working` panes that have been quiet for `idle_timeout_ms` back to `Idle`.
    pub fn check_idle_transitions(&mut self, now_ms: u64, idle_timeout_ms: u64) -> Vec<PaneId> {
        let mut changed = Vec::new();
        for (&pane_id, rec) in &mut self.panes {
            if matches!(rec.state, ActivityState::Working)
                && now_ms.saturating_sub(rec.last_output_ms) >= idle_timeout_ms
            {
                rec.state = ActivityState::Idle;
                changed.push(pane_id);
            }
        }
        changed
    }

    /// Immediately transitions `pane_id` from `Working` back to `Idle` (e.g., when a command
    /// finishes via OSC 133;D or an agent turn ends while focused).
    pub fn mark_idle(&mut self, pane_id: PaneId) -> bool {
        if let Some(rec) = self.panes.get_mut(&pane_id)
            && matches!(rec.state, ActivityState::Working)
        {
            rec.state = ActivityState::Idle;
            return true;
        }
        false
    }

    /// Triggers `NeedsAttention` (e.g. from BEL, OSC 9, or OSC 777) and appends a notification.
    /// If `is_focused` is true, records the notification as read without flagging the pane as needing attention.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_attention(
        &mut self,
        pane_id: PaneId,
        space_id: Option<SpaceId>,
        tab_id: Option<TabId>,
        title: Option<String>,
        message: String,
        now_ms: u64,
        is_focused: bool,
    ) {
        if !is_focused {
            let rec = self.panes.entry(pane_id).or_default();
            if !matches!(rec.state, ActivityState::Exited(_)) {
                rec.state = ActivityState::NeedsAttention {
                    message: message.clone(),
                    timestamp_ms: now_ms,
                };
            }
        }

        if self.notifications.len() >= MAX_NOTIFICATIONS {
            self.notifications.pop_back();
        }
        self.notifications.push_front(AttentionEvent {
            id: Uuid::new_v4(),
            pane_id,
            space_id,
            tab_id,
            title,
            message,
            timestamp_ms: now_ms,
            read: is_focused,
        });
    }

    /// Clears `NeedsAttention` on `pane_id` and marks its notifications as read when focused.
    pub fn mark_focused(&mut self, pane_id: PaneId) -> bool {
        let mut changed = false;
        if let Some(rec) = self.panes.get_mut(&pane_id)
            && matches!(rec.state, ActivityState::NeedsAttention { .. })
        {
            rec.state = ActivityState::Idle;
            changed = true;
        }
        for notif in &mut self.notifications {
            if notif.pane_id == pane_id && !notif.read {
                notif.read = true;
                changed = true;
            }
        }
        changed
    }

    pub fn mark_exited(&mut self, pane_id: PaneId, exit_code: Option<i32>) {
        let rec = self.panes.entry(pane_id).or_default();
        rec.state = ActivityState::Exited(exit_code);
    }

    /// Resets an `Exited` pane back to `Idle` when its shell session is restarted.
    pub fn clear_exited(&mut self, pane_id: PaneId) -> bool {
        if let Some(rec) = self.panes.get_mut(&pane_id)
            && matches!(rec.state, ActivityState::Exited(_))
        {
            rec.state = ActivityState::Idle;
            return true;
        }
        false
    }

    pub fn pane_state(&self, pane_id: PaneId) -> ActivityState {
        self.panes
            .get(&pane_id)
            .map(|r| r.state.clone())
            .unwrap_or(ActivityState::Idle)
    }

    pub fn tab_state(&self, tab: &Tab) -> ActivityState {
        let mut best = ActivityState::Idle;
        for pid in tab.pane_ids() {
            let state = self.pane_state(pid);
            if state.priority() > best.priority() {
                best = state;
            }
        }
        best
    }

    pub fn space_state(&self, space: &Space) -> ActivityState {
        let mut best = ActivityState::Idle;
        for tab in &space.tabs {
            let state = self.tab_state(tab);
            if state.priority() > best.priority() {
                best = state;
            }
        }
        best
    }

    pub fn notifications(&self) -> &VecDeque<AttentionEvent> {
        &self.notifications
    }

    pub fn unread_count(&self) -> usize {
        self.notifications.iter().filter(|n| !n.read).count()
    }

    pub fn mark_all_read(&mut self) {
        for n in &mut self.notifications {
            n.read = true;
        }
        for rec in self.panes.values_mut() {
            if matches!(rec.state, ActivityState::NeedsAttention { .. }) {
                rec.state = ActivityState::Idle;
            }
        }
    }

    pub fn clear_notifications(&mut self) {
        self.notifications.clear();
        for rec in self.panes.values_mut() {
            if matches!(rec.state, ActivityState::NeedsAttention { .. }) {
                rec.state = ActivityState::Idle;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_exited_resets_exited_pane_to_idle_and_preserves_other_states() {
        let mut tracker = ActivityTracker::new();
        let pane_a = PaneId::new();
        let pane_b = PaneId::new();
        tracker.register_pane(pane_a);
        tracker.register_pane(pane_b);

        tracker.mark_exited(pane_a, Some(1));
        assert_eq!(tracker.pane_state(pane_a), ActivityState::Exited(Some(1)));
        assert!(tracker.clear_exited(pane_a));
        assert_eq!(tracker.pane_state(pane_a), ActivityState::Idle);
        assert!(!tracker.clear_exited(pane_a));

        tracker.mark_output(pane_b, 1_000);
        assert_eq!(tracker.pane_state(pane_b), ActivityState::Working);
        assert!(!tracker.clear_exited(pane_b));
        assert_eq!(tracker.pane_state(pane_b), ActivityState::Working);
    }
}
