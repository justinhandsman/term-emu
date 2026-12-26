use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

pub const MIN_SPLIT_RATIO: f32 = 0.15;
pub const MAX_SPLIT_RATIO: f32 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneId(pub Uuid);

impl PaneId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PaneId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SplitId(pub Uuid);

impl SplitId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SplitId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitAxis {
    /// Left | Right (Split Right, ⌘D)
    Horizontal,
    /// Top / Bottom (Split Down, ⌘⇧D)
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDropZone {
    /// Swap the dragged pane with the target pane in place.
    Center,
    /// Re-dock the dragged pane to the left of the target pane.
    Left,
    /// Re-dock the dragged pane to the right of the target pane.
    Right,
    /// Re-dock the dragged pane above the target pane.
    Top,
    /// Re-dock the dragged pane below the target pane.
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width: width.max(0.0),
            height: height.max(0.0),
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.width * 0.5
    }

    pub fn center_y(&self) -> f32 {
        self.y + self.height * 0.5
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveResult {
    /// Target pane was removed and its parent split collapsed cleanly.
    Removed,
    /// Target pane was the sole root leaf of this split tree.
    RemovedRoot,
    /// Target pane was not found in this tree.
    NotFound,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SplitNode {
    Leaf {
        pane_id: PaneId,
    },
    Split {
        id: SplitId,
        axis: SplitAxis,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn leaf(pane_id: PaneId) -> Self {
        Self::Leaf { pane_id }
    }

    /// Replaces `old_id` with `new_id` in-place while preserving exact tree geometry.
    pub fn replace_pane_id(&mut self, old_id: PaneId, new_id: PaneId) -> bool {
        match self {
            SplitNode::Leaf { pane_id } if *pane_id == old_id => {
                *pane_id = new_id;
                true
            }
            SplitNode::Leaf { .. } => false,
            SplitNode::Split { first, second, .. } => {
                first.replace_pane_id(old_id, new_id) || second.replace_pane_id(old_id, new_id)
            }
        }
    }

    /// Splits the leaf matching `target` along `axis`, placing `target` in `first`
    /// and `new_pane` in `second` with a 0.5 split ratio.
    pub fn split_pane(&mut self, target: PaneId, axis: SplitAxis, new_pane: PaneId) -> bool {
        self.split_pane_side(target, axis, new_pane, false)
    }

    /// Splits the leaf matching `target` along `axis`. If `new_first` is true, `new_pane`
    /// is placed in `first` (left/top) and `target` in `second` (right/bottom).
    /// Automatically rebalances all splits along `axis` so sequential same-axis splits
    /// divide available space equally.
    pub fn split_pane_side(
        &mut self,
        target: PaneId,
        axis: SplitAxis,
        new_pane: PaneId,
        new_first: bool,
    ) -> bool {
        if self.split_pane_side_inner(target, axis, new_pane, new_first) {
            self.rebalance_axis(axis);
            true
        } else {
            false
        }
    }

    fn split_pane_side_inner(
        &mut self,
        target: PaneId,
        axis: SplitAxis,
        new_pane: PaneId,
        new_first: bool,
    ) -> bool {
        match self {
            SplitNode::Leaf { pane_id } if *pane_id == target => {
                let existing = *pane_id;
                let (first_id, second_id) = if new_first {
                    (new_pane, existing)
                } else {
                    (existing, new_pane)
                };
                *self = SplitNode::Split {
                    id: SplitId::new(),
                    axis,
                    ratio: 0.5,
                    first: Box::new(SplitNode::Leaf { pane_id: first_id }),
                    second: Box::new(SplitNode::Leaf { pane_id: second_id }),
                };
                true
            }
            SplitNode::Leaf { .. } => false,
            SplitNode::Split { first, second, .. } => {
                first.split_pane_side_inner(target, axis, new_pane, new_first)
                    || second.split_pane_side_inner(target, axis, new_pane, new_first)
            }
        }
    }

    /// Counts how many contiguous slots this subtree occupies along `axis`.
    /// A perpendicular split subtree counts as 1 slot along `axis`.
    pub fn count_axis_slots(&self, axis: SplitAxis) -> usize {
        match self {
            SplitNode::Leaf { .. } => 1,
            SplitNode::Split {
                axis: node_axis,
                first,
                second,
                ..
            } => {
                if *node_axis == axis {
                    first.count_axis_slots(axis) + second.count_axis_slots(axis)
                } else {
                    1
                }
            }
        }
    }

    /// Recursively rebalances every split node matching `axis` proportionally to
    /// its child slot counts along `axis`. Perpendicular splits recurse into both
    /// children so nested same-axis groups also balance cleanly.
    pub fn rebalance_axis(&mut self, axis: SplitAxis) {
        if let SplitNode::Split {
            axis: node_axis,
            ratio,
            first,
            second,
            ..
        } = self
        {
            if *node_axis == axis {
                let n_first = first.count_axis_slots(axis);
                let n_second = second.count_axis_slots(axis);
                *ratio = (n_first as f32 / (n_first + n_second).max(1) as f32)
                    .clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
            }
            first.rebalance_axis(axis);
            second.rebalance_axis(axis);
        }
    }

    /// Rebalances both horizontal and vertical split groups across the entire tree.
    pub fn rebalance_all(&mut self) {
        self.rebalance_axis(SplitAxis::Horizontal);
        self.rebalance_axis(SplitAxis::Vertical);
    }

    /// Wraps the entire current root in a new `SplitNode::Split` along `axis` with
    /// `first_ratio` (clamped to `[MIN_SPLIT_RATIO, MAX_SPLIT_RATIO]`).
    /// When `new_first` is false, the previous root stays in `first` and `new_pane`
    /// is placed in `second`.
    pub fn split_root_with_ratio(
        &mut self,
        axis: SplitAxis,
        new_pane: PaneId,
        first_ratio: f32,
        new_first: bool,
    ) {
        let old_root = std::mem::replace(self, SplitNode::Leaf { pane_id: new_pane });
        let new_leaf = SplitNode::Leaf { pane_id: new_pane };
        let (first, second) = if new_first {
            (Box::new(new_leaf), Box::new(old_root))
        } else {
            (Box::new(old_root), Box::new(new_leaf))
        };
        *self = SplitNode::Split {
            id: SplitId::new(),
            axis,
            ratio: first_ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
            first,
            second,
        };
    }

    /// Replaces leaf `target` in place with `replacement`, preserving all split ratios
    /// and tree geometry.
    pub fn replace_pane(&mut self, target: PaneId, replacement: PaneId) -> bool {
        match self {
            SplitNode::Leaf { pane_id } if *pane_id == target => {
                *pane_id = replacement;
                true
            }
            SplitNode::Leaf { .. } => false,
            SplitNode::Split { first, second, .. } => {
                first.replace_pane(target, replacement) || second.replace_pane(target, replacement)
            }
        }
    }

    /// Swaps two panes in place anywhere in the split tree.
    pub fn swap_panes(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b || !self.contains_pane(a) || !self.contains_pane(b) {
            return false;
        }
        self.swap_panes_unchecked(a, b);
        true
    }

    fn swap_panes_unchecked(&mut self, a: PaneId, b: PaneId) {
        match self {
            SplitNode::Leaf { pane_id } => {
                if *pane_id == a {
                    *pane_id = b;
                } else if *pane_id == b {
                    *pane_id = a;
                }
            }
            SplitNode::Split { first, second, .. } => {
                first.swap_panes_unchecked(a, b);
                second.swap_panes_unchecked(a, b);
            }
        }
    }

    /// Moves `source` onto `target` according to `zone` (swap in place for `Center`,
    /// or detach + re-dock onto `Left`/`Right`/`Top`/`Bottom` of `target`).
    pub fn move_pane(&mut self, source: PaneId, target: PaneId, zone: PaneDropZone) -> bool {
        if source == target || !self.contains_pane(source) || !self.contains_pane(target) {
            return false;
        }
        if zone == PaneDropZone::Center {
            return self.swap_panes(source, target);
        }

        // Remove source from its previous location first, then insert next to target.
        if self.remove_pane(source) != RemoveResult::Removed {
            return false;
        }

        let (axis, new_first) = match zone {
            PaneDropZone::Left => (SplitAxis::Horizontal, true),
            PaneDropZone::Right => (SplitAxis::Horizontal, false),
            PaneDropZone::Top => (SplitAxis::Vertical, true),
            PaneDropZone::Bottom => (SplitAxis::Vertical, false),
            PaneDropZone::Center => unreachable!(),
        };
        self.split_pane_side(target, axis, source, new_first)
    }

    /// Removes `target` from the tree, collapsing its parent split into the remaining sibling.
    pub fn remove_pane(&mut self, target: PaneId) -> RemoveResult {
        match self {
            SplitNode::Leaf { pane_id } => {
                if *pane_id == target {
                    RemoveResult::RemovedRoot
                } else {
                    RemoveResult::NotFound
                }
            }
            SplitNode::Split { first, second, .. } => {
                if matches!(first.as_ref(), SplitNode::Leaf { pane_id } if *pane_id == target) {
                    let replacement = std::mem::replace(
                        second.as_mut(),
                        SplitNode::Leaf { pane_id: target },
                    );
                    *self = replacement;
                    return RemoveResult::Removed;
                }
                if matches!(second.as_ref(), SplitNode::Leaf { pane_id } if *pane_id == target) {
                    let replacement = std::mem::replace(
                        first.as_mut(),
                        SplitNode::Leaf { pane_id: target },
                    );
                    *self = replacement;
                    return RemoveResult::Removed;
                }

                match first.remove_pane(target) {
                    RemoveResult::Removed => RemoveResult::Removed,
                    RemoveResult::RemovedRoot => {
                        let replacement = std::mem::replace(
                            second.as_mut(),
                            SplitNode::Leaf { pane_id: target },
                        );
                        *self = replacement;
                        RemoveResult::Removed
                    }
                    RemoveResult::NotFound => match second.remove_pane(target) {
                        RemoveResult::Removed => RemoveResult::Removed,
                        RemoveResult::RemovedRoot => {
                            let replacement = std::mem::replace(
                                first.as_mut(),
                                SplitNode::Leaf { pane_id: target },
                            );
                            *self = replacement;
                            RemoveResult::Removed
                        }
                        RemoveResult::NotFound => RemoveResult::NotFound,
                    },
                }
            }
        }
    }

    /// Removes `target` from the tree and, when a split collapses (`RemoveResult::Removed`),
    /// rebalances all remaining splits across both axes.
    pub fn remove_pane_and_rebalance(&mut self, target: PaneId) -> RemoveResult {
        let res = self.remove_pane(target);
        if res == RemoveResult::Removed {
            self.rebalance_all();
        }
        res
    }

    pub fn set_ratio(&mut self, split_id: SplitId, ratio: f32) -> bool {
        match self {
            SplitNode::Leaf { .. } => false,
            SplitNode::Split {
                id,
                ratio: current,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    *current = ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                    true
                } else {
                    first.set_ratio(split_id, ratio) || second.set_ratio(split_id, ratio)
                }
            }
        }
    }

    pub fn reset_ratio(&mut self, split_id: SplitId) -> bool {
        match self {
            SplitNode::Leaf { .. } => false,
            SplitNode::Split {
                id,
                axis,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    let target_axis = *axis;
                    self.rebalance_axis(target_axis);
                    true
                } else {
                    first.reset_ratio(split_id) || second.reset_ratio(split_id)
                }
            }
        }
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_panes(&mut out);
        out
    }

    fn collect_panes(&self, out: &mut Vec<PaneId>) {
        match self {
            SplitNode::Leaf { pane_id } => out.push(*pane_id),
            SplitNode::Split { first, second, .. } => {
                first.collect_panes(out);
                second.collect_panes(out);
            }
        }
    }

    pub fn contains_pane(&self, target: PaneId) -> bool {
        match self {
            SplitNode::Leaf { pane_id } => *pane_id == target,
            SplitNode::Split { first, second, .. } => {
                first.contains_pane(target) || second.contains_pane(target)
            }
        }
    }

    pub fn first_pane(&self) -> PaneId {
        match self {
            SplitNode::Leaf { pane_id } => *pane_id,
            SplitNode::Split { first, .. } => first.first_pane(),
        }
    }

    pub fn pane_count(&self) -> usize {
        match self {
            SplitNode::Leaf { .. } => 1,
            SplitNode::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// Deterministically computes bounding rectangles for every leaf pane within `bounds`.
    pub fn compute_rects(&self, bounds: Rect, gutter: f32) -> Vec<(PaneId, Rect)> {
        let mut rects = Vec::new();
        self.compute_rects_inner(bounds, gutter, &mut rects);
        rects
    }

    fn compute_rects_inner(&self, bounds: Rect, gutter: f32, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            SplitNode::Leaf { pane_id } => out.push((*pane_id, bounds)),
            SplitNode::Split {
                axis,
                ratio,
                first,
                second,
                ..
            } => {
                let clamped = ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                match axis {
                    SplitAxis::Horizontal => {
                        let available = (bounds.width - gutter).max(0.0);
                        let first_w = available * clamped;
                        let second_w = (available - first_w).max(0.0);
                        let first_rect = Rect::new(bounds.x, bounds.y, first_w, bounds.height);
                        let second_rect = Rect::new(
                            bounds.x + first_w + gutter,
                            bounds.y,
                            second_w,
                            bounds.height,
                        );
                        first.compute_rects_inner(first_rect, gutter, out);
                        second.compute_rects_inner(second_rect, gutter, out);
                    }
                    SplitAxis::Vertical => {
                        let available = (bounds.height - gutter).max(0.0);
                        let first_h = available * clamped;
                        let second_h = (available - first_h).max(0.0);
                        let first_rect = Rect::new(bounds.x, bounds.y, bounds.width, first_h);
                        let second_rect = Rect::new(
                            bounds.x,
                            bounds.y + first_h + gutter,
                            bounds.width,
                            second_h,
                        );
                        first.compute_rects_inner(first_rect, gutter, out);
                        second.compute_rects_inner(second_rect, gutter, out);
                    }
                }
            }
        }
    }

    /// Finds the geometrically nearest neighbor pane in `direction` from `from`.
    pub fn find_neighbor(
        &self,
        from: PaneId,
        direction: Direction,
        bounds: Rect,
        gutter: f32,
    ) -> Option<PaneId> {
        let rects = self.compute_rects(bounds, gutter);
        let (_, origin) = rects.iter().copied().find(|(id, _)| *id == from)?;

        let eps = 0.5;
        let mut best: Option<(PaneId, bool, f32)> = None;

        for (candidate_id, rect) in rects {
            if candidate_id == from {
                continue;
            }

            let (in_direction, primary_gap, overlap, perp_dist) = match direction {
                Direction::Right => {
                    let valid = rect.x >= origin.right() - eps;
                    let gap = (rect.x - origin.right()).max(0.0);
                    let overlap = interval_overlap(origin.y, origin.bottom(), rect.y, rect.bottom());
                    let perp = (rect.center_y() - origin.center_y()).abs();
                    (valid, gap, overlap > 0.0, perp)
                }
                Direction::Left => {
                    let valid = rect.right() <= origin.x + eps;
                    let gap = (origin.x - rect.right()).max(0.0);
                    let overlap = interval_overlap(origin.y, origin.bottom(), rect.y, rect.bottom());
                    let perp = (rect.center_y() - origin.center_y()).abs();
                    (valid, gap, overlap > 0.0, perp)
                }
                Direction::Down => {
                    let valid = rect.y >= origin.bottom() - eps;
                    let gap = (rect.y - origin.bottom()).max(0.0);
                    let overlap = interval_overlap(origin.x, origin.right(), rect.x, rect.right());
                    let perp = (rect.center_x() - origin.center_x()).abs();
                    (valid, gap, overlap > 0.0, perp)
                }
                Direction::Up => {
                    let valid = rect.bottom() <= origin.y + eps;
                    let gap = (origin.y - rect.bottom()).max(0.0);
                    let overlap = interval_overlap(origin.x, origin.right(), rect.x, rect.right());
                    let perp = (rect.center_x() - origin.center_x()).abs();
                    (valid, gap, overlap > 0.0, perp)
                }
            };

            if !in_direction {
                continue;
            }

            // Score favors smaller primary gap first, then closer perpendicular alignment.
            let score = primary_gap * 10.0 + perp_dist;
            let replace = match best {
                None => true,
                Some((_, best_overlap, best_score)) => {
                    (overlap && !best_overlap) || (overlap == best_overlap && score < best_score)
                }
            };
            if replace {
                best = Some((candidate_id, overlap, score));
            }
        }

        best.map(|(id, _, _)| id)
    }

    pub fn next_pane(&self, current: PaneId) -> Option<PaneId> {
        let panes = self.pane_ids();
        if panes.len() <= 1 {
            return None;
        }
        let idx = panes.iter().position(|id| *id == current)?;
        Some(panes[(idx + 1) % panes.len()])
    }

    pub fn prev_pane(&self, current: PaneId) -> Option<PaneId> {
        let panes = self.pane_ids();
        if panes.len() <= 1 {
            return None;
        }
        let idx = panes.iter().position(|id| *id == current)?;
        Some(panes[(idx + panes.len() - 1) % panes.len()])
    }
}

fn interval_overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}
