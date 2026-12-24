use crate::theme::px;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{Theme as BezelTheme, frame_shadows};
use gpui::{
    AnyElement, App, ClickEvent, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, StatefulInteractiveElement, Styled, Window, div,
};
use std::time::Instant;

/// Maximum number of recent frame intervals retained in the rolling sparkline buffer.
pub const DEV_HUD_MAX_FRAME_SAMPLES: usize = 40;

/// Ceiling frame duration (in ms) used to normalize sparkline bar heights (~30fps = 33.3ms).
const SPARKLINE_MAX_MS: f32 = 36.0;

#[derive(Debug, Clone)]
pub struct DevHudState {
    frame_times_ms: Vec<f32>,
    last_frame_at: Option<Instant>,
    pub last_keystroke: Option<String>,
    pub last_action: Option<String>,
    pub active_pane_label: String,
    pub active_focus_label: String,
    pub render_count: u64,
    pub app_zoom_pct: u32,
}

impl Default for DevHudState {
    fn default() -> Self {
        Self::new()
    }
}

impl DevHudState {
    pub fn new() -> Self {
        Self {
            frame_times_ms: Vec::with_capacity(DEV_HUD_MAX_FRAME_SAMPLES),
            last_frame_at: None,
            last_keystroke: None,
            last_action: None,
            active_pane_label: "—".to_string(),
            active_focus_label: "Workspace".to_string(),
            render_count: 0,
            app_zoom_pct: 100,
        }
    }

    /// Records a render frame timestamp, updating the rolling frame-time buffer and render count.
    pub fn record_frame(&mut self, now: Instant) {
        self.render_count = self.render_count.saturating_add(1);
        if let Some(prev) = self.last_frame_at {
            let dt_ms = now.saturating_duration_since(prev).as_secs_f32() * 1000.0;
            if dt_ms.is_finite() && dt_ms > 0.0 {
                // Clamp idle pauses between on-demand redraws so sparklines stay informative.
                let sample = dt_ms.clamp(0.1, 500.0);
                if self.frame_times_ms.len() >= DEV_HUD_MAX_FRAME_SAMPLES {
                    self.frame_times_ms.remove(0);
                }
                self.frame_times_ms.push(sample);
            }
        }
        self.last_frame_at = Some(now);
    }

    /// Average frame interval in milliseconds across the rolling buffer.
    pub fn avg_frame_ms(&self) -> f32 {
        if self.frame_times_ms.is_empty() {
            return 0.0;
        }
        let sum: f32 = self.frame_times_ms.iter().copied().sum();
        sum / self.frame_times_ms.len() as f32
    }

    /// Estimated FPS derived from the rolling average frame interval.
    pub fn current_fps(&self) -> f32 {
        let avg = self.avg_frame_ms();
        if avg > 0.001 {
            (1000.0 / avg).min(999.0)
        } else {
            0.0
        }
    }

    /// Rolling slice of recent frame durations in milliseconds (oldest -> newest).
    pub fn frame_samples(&self) -> &[f32] {
        &self.frame_times_ms
    }

    pub fn record_keystroke(&mut self, key: impl Into<String>) {
        self.last_keystroke = Some(key.into());
    }

    pub fn record_action(&mut self, action: impl Into<String>) {
        self.last_action = Some(action.into());
    }

    pub fn reset_frame_timer(&mut self) {
        self.last_frame_at = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FpsTone {
    Good,
    Warn,
    Bad,
}

fn fps_tone(fps: f32) -> FpsTone {
    if fps >= 55.0 {
        FpsTone::Good
    } else if fps >= 30.0 {
        FpsTone::Warn
    } else {
        FpsTone::Bad
    }
}

fn sample_bar_color(ms: f32, bt: &BezelTheme) -> Hsla {
    if ms <= 18.2 {
        bt.success
    } else if ms <= 33.4 {
        bt.warning
    } else {
        bt.danger
    }
}

/// Renders a sleek floating bottom-right dark glass GPUI diagnostics HUD pill.
pub fn render_dev_hud(
    state: &DevHudState,
    pane_count: usize,
    agent_count: usize,
    bt: &BezelTheme,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fps = state.current_fps();
    let avg_ms = state.avg_frame_ms();
    let samples = state.frame_samples();

    let fps_color = if samples.is_empty() {
        bt.text_muted
    } else {
        match fps_tone(fps) {
            FpsTone::Good => bt.success,
            FpsTone::Warn => bt.warning,
            FpsTone::Bad => bt.danger,
        }
    };

    let fps_label = if samples.is_empty() {
        "— FPS".to_string()
    } else {
        format!("{:.0} FPS", fps)
    };
    let avg_label = if samples.is_empty() {
        "— ms".to_string()
    } else {
        format!("{:.1}ms", avg_ms)
    };

    let hover_bg = bt.element_hover;
    let bar_max_h: f32 = 24.0;
    let empty_slots = DEV_HUD_MAX_FRAME_SAMPLES.saturating_sub(samples.len());

    let mut sparkline_bars: Vec<AnyElement> = Vec::with_capacity(DEV_HUD_MAX_FRAME_SAMPLES);
    for idx in 0..empty_slots {
        sparkline_bars.push(
            div()
                .id(("dev-hud-bar-empty", idx))
                .flex_1()
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(bt.border_faint.opacity(0.45))
                .into_any_element(),
        );
    }
    for (idx, &ms) in samples.iter().enumerate() {
        let ratio = (ms / SPARKLINE_MAX_MS).clamp(0.08, 1.0);
        let h_val = (ratio * bar_max_h).max(2.0);
        let color = sample_bar_color(ms, bt);
        sparkline_bars.push(
            div()
                .id(("dev-hud-bar", idx))
                .flex_1()
                .h(px(h_val))
                .rounded(px(1.5))
                .bg(color.opacity(0.88))
                .into_any_element(),
        );
    }

    let last_key = state.last_keystroke.as_deref().unwrap_or("—");
    let last_action = state.last_action.as_deref().unwrap_or("—");
    let panes_agents = format!("{pane_count} / {agent_count}");

    div()
        .id("dev-diagnostics-hud")
        .occlude()
        .absolute()
        .bottom(px(34.0))
        .right(px(14.0))
        .w(px(280.0))
        .rounded(px(11.0))
        .bg(bt.surface_overlay.opacity(0.94))
        .border_1()
        .border_color(bt.border)
        .shadow(frame_shadows())
        .font_family(bt.font_sans.clone())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // Top metrics header row
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        // Live FPS badge
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(fps_color.opacity(0.16))
                                .border_1()
                                .border_color(fps_color.opacity(0.45))
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fps_color)
                                .child(fps_label),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child(avg_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_none()
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(format!("#{} · {}%", state.render_count, state.app_zoom_pct)),
                        )
                        .child(
                            div()
                                .id("dev-hud-close-btn")
                                .size(px(18.0))
                                .rounded(px(4.5))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(on_close)
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                ),
        )
        // Mini GPU frame-time sparkline bar chart
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .bg(bt.band.opacity(0.75))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .w_full()
                        .h(px(bar_max_h + 2.0))
                        .flex()
                        .items_end()
                        .gap(px(1.5))
                        .children(sparkline_bars),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(9.0))
                        .text_color(bt.text_faint)
                        .child("FRAME TIME (40f)")
                        .child("16.6ms = 60fps"),
                ),
        )
        // Metadata rows
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .flex()
                .flex_col()
                .gap(px(3.5))
                .child(hud_meta_row("Pane", &state.active_pane_label, bt))
                .child(hud_meta_row("Focus", &state.active_focus_label, bt))
                .child(hud_meta_row("Last Key", last_key, bt))
                .child(hud_meta_row("Last Action", last_action, bt))
                .child(hud_meta_row("Panes / Agents", &panes_agents, bt)),
        )
        .into_any_element()
}

fn hud_meta_row(label: &str, value: &str, bt: &BezelTheme) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .text_size(px(10.5))
                .text_color(bt.text_faint)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .font_family(bt.font_mono.clone())
                .text_size(px(10.5))
                .text_color(bt.text)
                .child(value.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn record_frame_computes_avg_ms_and_fps_accurately() {
        let mut hud = DevHudState::new();
        assert_eq!(hud.render_count, 0);
        assert_eq!(hud.avg_frame_ms(), 0.0);
        assert_eq!(hud.current_fps(), 0.0);
        assert!(hud.frame_samples().is_empty());

        let t0 = Instant::now();
        hud.record_frame(t0);
        assert_eq!(hud.render_count, 1);
        assert!(hud.frame_samples().is_empty());

        // Simulate 60fps (~16ms intervals)
        hud.record_frame(t0 + Duration::from_millis(16));
        hud.record_frame(t0 + Duration::from_millis(32));
        hud.record_frame(t0 + Duration::from_millis(48));

        assert_eq!(hud.render_count, 4);
        assert_eq!(hud.frame_samples().len(), 3);
        assert!((hud.avg_frame_ms() - 16.0).abs() < 0.05);
        assert!((hud.current_fps() - 62.5).abs() < 0.2);
        assert_eq!(fps_tone(hud.current_fps()), FpsTone::Good);
    }

    #[test]
    fn frame_ring_buffer_caps_at_forty_samples() {
        let mut hud = DevHudState::new();
        let base = Instant::now();
        hud.record_frame(base);

        // Push 20 slow frames (40ms), then 40 fast frames (10ms)
        let mut cursor = base;
        for _ in 0..20 {
            cursor += Duration::from_millis(40);
            hud.record_frame(cursor);
        }
        for _ in 0..40 {
            cursor += Duration::from_millis(10);
            hud.record_frame(cursor);
        }

        assert_eq!(hud.frame_samples().len(), DEV_HUD_MAX_FRAME_SAMPLES);
        assert_eq!(hud.render_count, 61);
        // Old 40ms frames should have been evicted completely, leaving only 10ms frames.
        assert!((hud.avg_frame_ms() - 10.0).abs() < 0.05);
        assert!((hud.current_fps() - 100.0).abs() < 0.5);
    }

    #[test]
    fn fps_tone_thresholds_and_metadata_recording() {
        assert_eq!(fps_tone(60.0), FpsTone::Good);
        assert_eq!(fps_tone(55.0), FpsTone::Good);
        assert_eq!(fps_tone(54.9), FpsTone::Warn);
        assert_eq!(fps_tone(30.0), FpsTone::Warn);
        assert_eq!(fps_tone(29.9), FpsTone::Bad);

        let mut hud = DevHudState::new();
        hud.record_keystroke("⌘⌥⇧D");
        hud.record_action("ToggleDevHud");
        assert_eq!(hud.last_keystroke.as_deref(), Some("⌘⌥⇧D"));
        assert_eq!(hud.last_action.as_deref(), Some("ToggleDevHud"));
    }
}
