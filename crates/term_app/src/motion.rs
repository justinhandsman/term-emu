use gpui_kit::base::{Easing, MotionReveal, Presence, PresenceSample, Spring, Transition, spring};
use gpui_kit::{AnyElement, App, Context, ElementId, IntoElement, ParentElement, Styled, Window, div};
use std::time::Duration;

/// Emil Kowalski's crisp UI ease-out curve (`cubic-bezier(0.23, 1, 0.32, 1)`):
/// starts fast for instant perceived responsiveness, settles silently.
pub const EASE_OUT_STRONG: Easing = Easing::CubicBezier {
    x1: 0.23,
    y1: 1.0,
    x2: 0.32,
    y2: 1.0,
};

/// Apple iOS/macOS sheet & drawer curve (`cubic-bezier(0.32, 0.72, 0, 1)`).
pub const EASE_SHEET: Easing = Easing::CubicBezier {
    x1: 0.32,
    y1: 0.72,
    x2: 0.0,
    y2: 1.0,
};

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
        .with_damping(0.92)
        .with_epsilon(0.002)
}

/// Snappy critically-damped modal spring for Settings open, close, and Peek transitions.
pub fn modal_spring() -> Spring {
    Spring::new(Duration::from_millis(220))
        .with_damping(1.0)
        .with_epsilon(0.002)
}

/// Fast indicator glide for the Settings sidebar active highlight.
pub fn nav_spring() -> Spring {
    Spring::new(Duration::from_millis(190))
        .with_damping(1.0)
        .with_epsilon(0.25)
}

/// Critically-damped spring for smooth vertical expand/collapse reveals (`MotionReveal`).
pub fn reveal_spring() -> Spring {
    Spring::new(Duration::from_millis(235))
        .with_damping(1.0)
        .with_epsilon(0.002)
}

/// 1:1 tracking while dragging, critically-damped silky glide to target notch on click or release.
pub fn slider_spring(is_dragging: bool) -> Spring {
    Spring::new(Duration::from_millis(195))
        .with_damping(1.0)
        .with_epsilon(0.002)
        .with_travel(!is_dragging)
}

/// Smooth critically-damped glide for live meters (context bar, context ring, todo progress ring).
pub fn progress_spring() -> Spring {
    Spring::new(Duration::from_millis(290))
        .with_damping(1.0)
        .with_epsilon(0.002)
}

/// Crisp, origin-aware enter/exit transition for popovers and anchored drawers (`200ms`).
pub fn popover_transition() -> Transition {
    Transition::new(Duration::from_millis(200)).easing(EASE_OUT_STRONG)
}

/// Smooth Apple-sheet transition for floating panels, notification center, and toast stacks (`240ms`).
pub fn sheet_transition() -> Transition {
    Transition::new(Duration::from_millis(240)).easing(EASE_SHEET)
}

/// Smooth eased fade transition (respects `App::reduce_motion`).
pub fn fade_transition(ms: u64) -> Transition {
    Transition::new(Duration::from_millis(ms)).easing(EASE_OUT_STRONG)
}

#[inline]
pub fn spring_f32(
    id: impl Into<ElementId>,
    target: f32,
    policy: Spring,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    spring(id.into(), target, policy, window, cx)
}

/// Interruptible enter + exit presence tracker (always initializes from `0.0`,
/// reverses smoothly mid-flight on close, and respects `App::reduce_motion`).
#[inline]
pub fn sample_presence(
    id: impl Into<ElementId>,
    present: bool,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> PresenceSample {
    Presence::new(id.into(), present)
        .transition(policy)
        .sample(window, cx)
}

/// Smooth one-shot enter progress (`0.0 -> 1.0`) keyed by view/page identity, so switching
/// pages, tabs, or inspector stages genuinely cross-fades & settles instead of snapping.
#[inline]
pub fn sample_enter(
    id: impl Into<ElementId>,
    ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    Presence::new(id.into(), true)
        .transition(fade_transition(ms))
        .sample(window, cx)
        .progress
}

/// Measured, clipped, spring-driven vertical reveal for expandable sections (work groups,
/// tool I/O drawers, read groups, subagent docks, queued trays).
/// Lazily constructs `child` only while open or animating closed, keeping collapsed rows zero-cost.
pub fn smooth_reveal<V: 'static>(
    id: impl Into<ElementId> + Clone,
    open: bool,
    window: &mut Window,
    cx: &mut Context<V>,
    build_child: impl FnOnce(&mut Window, &mut Context<V>) -> AnyElement,
) -> Option<AnyElement> {
    let elem_id: ElementId = id.into();
    let t = spring_f32(
        elem_id.clone(),
        if open { 1.0 } else { 0.0 },
        reveal_spring(),
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    if !open && t <= 0.004 {
        return None;
    }
    let child = build_child(window, cx);
    let faded = div()
        .w_full()
        .opacity((0.15 + 0.85 * t).clamp(0.0, 1.0))
        .child(child)
        .into_any_element();
    Some(MotionReveal::new(elem_id, t, faded).into_any_element())
}
