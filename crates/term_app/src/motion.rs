use gpui_kit::base::{Spring, Transition, spring, transition};
use gpui_kit::{App, Window};
use std::time::Duration;

/// Critically-damped panel spring synced to GPUI's native vsync frame loop.
/// Retargetable and velocity-preserving when interrupted mid-flight (`⌃⌘E`, file viewer switches).
pub fn panel_spring(is_dragging: bool) -> Spring {
    Spring::new(Duration::from_millis(240))
        .with_damping(1.0)
        .with_epsilon(0.5)
        .with_travel(!is_dragging)
}

/// Crisp popover/tray spring for the Dock `+` long-hover launcher.
/// Slight tactile lift without cartoon bounce.
pub fn tray_spring() -> Spring {
    Spring::new(Duration::from_millis(220))
        .with_damping(0.90)
        .with_epsilon(0.002)
}

/// Snappy critically-damped modal spring for Settings open, close, and Peek transitions.
pub fn modal_spring() -> Spring {
    Spring::new(Duration::from_millis(230))
        .with_damping(1.0)
        .with_epsilon(0.002)
}

/// Fast indicator glide for the Settings sidebar active highlight.
pub fn nav_spring() -> Spring {
    Spring::new(Duration::from_millis(190))
        .with_damping(1.0)
        .with_epsilon(0.25)
}

/// Smooth eased fade transition (respects `App::reduce_motion`).
pub fn fade_transition(ms: u64) -> Transition {
    Transition::new(Duration::from_millis(ms))
}

#[inline]
pub fn spring_f32(
    id: impl Into<gpui_kit::base::TransitionId>,
    target: f32,
    policy: Spring,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    spring(id, target, policy, window, cx)
}

#[inline]
pub fn transition_f32(
    id: impl Into<gpui_kit::base::TransitionId>,
    target: f32,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    transition(id, target, policy, window, cx)
}
