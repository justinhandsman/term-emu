use parking_lot::Mutex;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Input-hold window during which active visible panes pace at 120 Hz (`8 ms`).
pub const INPUT_HOLD_MS: u64 = 1000;
pub const INPUT_HOLD: Duration = Duration::from_millis(INPUT_HOLD_MS);

/// Minimum interval between macOS Low Power Mode OS checks.
pub const POWER_POLL: Duration = Duration::from_secs(2);

/// Idle duration after which cursor blink automatically pauses on a solid cursor.
pub const IDLE_BLINK_TIMEOUT: Duration = Duration::from_secs(10);

/// Debounce hold before sending `SIGWINCH` while the shell sits at an idle prompt.
pub const PROMPT_HOLD_MS: u64 = 100;

/// Adaptive scroll resampler upper delay cap (`50 ms`).
pub const SCROLL_MAX_DELAY: Duration = Duration::from_millis(50);

/// Per-frame ease factor for gradually reducing resampler latency once jitter subsides.
pub const SCROLL_EASE: f64 = 0.02;

/// Maximum inter-event spacing considered part of a continuous scroll stream (`25 ms`).
pub const SCROLL_GAP: Duration = Duration::from_millis(25);

/// Sliding window for tracking peak scroll arrival jitter (`1 s`).
const PEAK_WINDOW_SECS: f64 = 1.0;

/// Nominal 60 Hz frame period used to seed the first segment of a scroll burst.
const NOMINAL_60HZ_SECS: f64 = 1.0 / 60.0;

pub const CADENCE_120HZ: Duration = Duration::from_millis(8);
pub const CADENCE_60HZ: Duration = Duration::from_millis(16);
pub const CADENCE_30HZ: Duration = Duration::from_millis(33);
pub const CADENCE_BACKGROUND: Duration = Duration::from_millis(250);

static LOW_POWER_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

#[cfg(target_os = "macos")]
fn query_os_low_power_mode() -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};

    // SAFETY: `NSProcessInfo.processInfo` is a thread-safe Foundation singleton;
    // `respondsToSelector:` guards `isLowPowerModeEnabled` (macOS 12+).
    unsafe {
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        if info.is_null() {
            return false;
        }
        let responds: Bool = msg_send![info, respondsToSelector: sel!(isLowPowerModeEnabled)];
        if !responds.as_bool() {
            return false;
        }
        let enabled: Bool = msg_send![info, isLowPowerModeEnabled];
        enabled.as_bool()
    }
}

#[cfg(not(target_os = "macos"))]
fn query_os_low_power_mode() -> bool {
    false
}

/// Returns whether macOS Low Power Mode is active, cached process-wide for [`POWER_POLL`] (2 s)
/// so wakeup loops incur zero per-frame OS calls.
pub fn is_low_power_mode() -> bool {
    is_low_power_mode_at(Instant::now())
}

fn is_low_power_mode_at(now: Instant) -> bool {
    let mut cache = LOW_POWER_CACHE.lock();
    if let Some((checked_at, val)) = *cache
        && now.saturating_duration_since(checked_at) < POWER_POLL
    {
        return val;
    }
    let val = query_os_low_power_mode();
    *cache = Some((now, val));
    val
}

/// Returns `true` when the macOS app is hidden or the host `NSWindow` is completely occluded
/// (minimized, on another Space, or fully covered by another window).
///
/// Safely falls back to `false` on non-macOS targets, headless driver runs, or if the
/// window handle cannot be queried.
#[cfg(target_os = "macos")]
pub fn is_macos_window_occluded(window: &gpui_kit::Window) -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        return false;
    }

    // SAFETY: Called on the GPUI main/UI thread where AppKit `NSApplication` and `NSWindow`
    // queries are valid; null pointers are guarded before sending messages.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            let hidden: Bool = msg_send![app, isHidden];
            if hidden.as_bool() {
                return true;
            }
        }
    }

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return false;
    };
    let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
    if ns_view.is_null() {
        return false;
    }
    unsafe {
        let ns_window: *mut AnyObject = msg_send![ns_view, window];
        if ns_window.is_null() {
            return false;
        }
        // NSWindowOcclusionStateVisible = 1 << 1
        const NS_WINDOW_OCCLUSION_STATE_VISIBLE: usize = 1 << 1;
        let state: usize = msg_send![ns_window, occlusionState];
        (state & NS_WINDOW_OCCLUSION_STATE_VISIBLE) == 0
    }
}

#[cfg(not(target_os = "macos"))]
pub fn is_macos_window_occluded(_window: &gpui_kit::Window) -> bool {
    false
}

/// Adaptive input-hold frame pacer (`120 -> 60 -> 30 -> 4 Hz`, or `None` when hidden/occluded)
/// plus 10-second idle cursor-blink pause tracking.
#[derive(Debug, Clone)]
pub struct FramePacer {
    last_input_at: Instant,
    last_blink_activity_at: Instant,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePacer {
    pub fn new() -> Self {
        Self::new_at(Instant::now())
    }

    pub fn new_at(now: Instant) -> Self {
        Self {
            last_input_at: now,
            last_blink_activity_at: now,
        }
    }

    /// Marks recent user interaction (keystroke, paste, click/drag, or scroll), keeping
    /// the pane at 120 Hz for [`INPUT_HOLD_MS`] and waking cursor blink.
    pub fn note_input(&mut self) {
        self.note_input_at(Instant::now());
    }

    pub fn note_input_at(&mut self, now: Instant) {
        self.last_input_at = now;
        self.last_blink_activity_at = now;
    }

    /// Marks pane focus, resuming cursor blink and giving an immediate responsive window.
    pub fn note_focus(&mut self) {
        self.note_focus_at(Instant::now());
    }

    pub fn note_focus_at(&mut self, now: Instant) {
        self.last_input_at = now;
        self.last_blink_activity_at = now;
    }

    #[inline]
    pub fn within_input_hold(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_input_at) < INPUT_HOLD
    }

    /// Returns `true` while cursor blinking should remain active (within [`IDLE_BLINK_TIMEOUT`]
    /// of the last keyboard/input or focus event).
    pub fn should_blink(&self) -> bool {
        self.should_blink_at(Instant::now())
    }

    #[inline]
    pub fn should_blink_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_blink_activity_at) < IDLE_BLINK_TIMEOUT
    }

    /// Computes the wakeup coalesce cadence, or `None` when the pane is hidden/occluded
    /// and repaints should be skipped completely.
    pub fn coalesce_interval(
        &self,
        is_tab_visible: bool,
        window_active: bool,
        is_focused: bool,
        occluded: bool,
    ) -> Option<Duration> {
        let now = Instant::now();
        let low_power = is_low_power_mode();
        self.coalesce_interval_at(
            now,
            is_tab_visible,
            window_active,
            is_focused,
            occluded,
            low_power,
        )
    }

    /// Deterministic cadence calculation for tests and custom power overrides.
    pub fn coalesce_interval_at(
        &self,
        now: Instant,
        is_tab_visible: bool,
        window_active: bool,
        is_focused: bool,
        occluded: bool,
        low_power: bool,
    ) -> Option<Duration> {
        if !is_tab_visible || occluded {
            return None;
        }
        if !window_active {
            return Some(CADENCE_BACKGROUND);
        }
        if self.within_input_hold(now) {
            return Some(CADENCE_120HZ);
        }
        if low_power || !is_focused {
            return Some(CADENCE_30HZ);
        }
        Some(CADENCE_60HZ)
    }
}

/// 1-second monotone sliding-window maximum tracker for scroll arrival jitter.
#[derive(Debug, Default, Clone)]
struct SlidingPeak {
    entries: VecDeque<(f64, f64)>,
}

impl SlidingPeak {
    fn record(&mut self, t_s: f64, val: f64) {
        self.evict(t_s);
        while let Some(&(_, back_val)) = self.entries.back() {
            if back_val <= val {
                self.entries.pop_back();
            } else {
                break;
            }
        }
        self.entries.push_back((t_s, val));
    }

    fn max(&mut self, t_s: f64) -> f64 {
        self.evict(t_s);
        self.entries.front().map_or(0.0, |&(_, v)| v)
    }

    fn evict(&mut self, t_s: f64) {
        while let Some(&(front_t, _)) = self.entries.front() {
            if t_s - front_t > PEAK_WINDOW_SECS {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }
}

/// Adaptive display-paced scroll resampler (Tern `lib/window/src/resample.rs` port).
///
/// Smooths 60 Hz macOS trackpad momentum events onto 120 Hz ProMotion frames by evaluating
/// the cumulative scroll curve at `now - delay`, where `delay` tracks the 1-second sliding
/// peak of arrival jitter (clamped to [`SCROLL_MAX_DELAY`]) and gently eases down with
/// [`SCROLL_EASE`] while conserving total delta with zero loss.
#[derive(Debug, Clone)]
pub struct ScrollResampler {
    epoch: Option<Instant>,
    /// Monotone piecewise-linear cumulative knots `(time_secs, cumulative_px)`.
    samples: VecDeque<(f64, f64)>,
    total_in: f64,
    emitted: f64,
    last_push_s: Option<f64>,
    last_eval_s: Option<f64>,
    delay_s: f64,
    peak: SlidingPeak,
}

impl Default for ScrollResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollResampler {
    pub fn new() -> Self {
        Self {
            epoch: None,
            samples: VecDeque::with_capacity(16),
            total_in: 0.0,
            emitted: 0.0,
            last_push_s: None,
            last_eval_s: None,
            delay_s: NOMINAL_60HZ_SECS,
            peak: SlidingPeak::default(),
        }
    }

    #[inline]
    fn to_secs(&mut self, now: Instant) -> f64 {
        let epoch = *self.epoch.get_or_insert(now);
        if now >= epoch {
            now.duration_since(epoch).as_secs_f64()
        } else {
            -(epoch.duration_since(now).as_secs_f64())
        }
    }

    /// Returns `true` when un-emitted scroll delta remains in the queue.
    #[inline]
    pub fn has_pending(&self) -> bool {
        (self.total_in - self.emitted).abs() > 1e-4
    }

    /// Current adaptive smoothing delay in seconds.
    #[allow(dead_code)]
    #[inline]
    pub fn current_delay(&self) -> Duration {
        Duration::from_secs_f64(self.delay_s.clamp(0.0, SCROLL_MAX_DELAY.as_secs_f64()))
    }

    /// Queues a precise pixel scroll delta at timestamp `now`.
    pub fn push(&mut self, now: Instant, delta_y: f32) {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        let t_s = self.to_secs(now);
        let gap_s = SCROLL_GAP.as_secs_f64();
        let max_delay_s = SCROLL_MAX_DELAY.as_secs_f64();

        let prev_total = self.total_in;
        self.total_in += delta_y as f64;

        let is_continuous = self
            .last_push_s
            .is_some_and(|prev_t| t_s >= prev_t && (t_s - prev_t) <= gap_s);

        if let Some(prev_t) = self.last_push_s
            && is_continuous
        {
            let dt = (t_s - prev_t).clamp(0.0, max_delay_s);
            if dt > 0.0 {
                self.peak.record(t_s, dt);
                let target = self.peak.max(t_s).min(max_delay_s);
                if target > self.delay_s {
                    self.delay_s = target;
                }
            }
            // If the queue drained just before a slightly late continuous event arrived,
            // anchor the new segment at `(prev_t, prev_total)` so interpolation stays smooth.
            if self.samples.is_empty() {
                self.samples.push_back((prev_t, prev_total));
            }
        } else {
            // New burst after idle or gap > GAP: seed a lead-in anchor so the first
            // delta interpolates smoothly across frames instead of jumping at once.
            let seed_dt = self.delay_s.clamp(0.008, max_delay_s);
            let anchor_t = if let Some(&(last_t, _)) = self.samples.back() {
                (t_s - seed_dt).max(last_t)
            } else {
                t_s - seed_dt
            };
            if self.samples.is_empty() {
                self.samples.push_back((anchor_t, prev_total));
                self.last_eval_s = Some(anchor_t);
            } else if let Some(&(last_t, _)) = self.samples.back()
                && anchor_t > last_t
            {
                self.samples.push_back((anchor_t, prev_total));
            }
        }

        if let Some((last_t, last_pos)) = self.samples.back_mut()
            && t_s <= *last_t
        {
            // Coalesce same-timestamp or out-of-order push onto the latest knot.
            *last_pos = self.total_in;
        } else {
            self.samples.push_back((t_s, self.total_in));
        }

        self.last_push_s = Some(t_s);
    }

    /// Samples the smoothed scroll delta for the display frame at `now`.
    pub fn sample(&mut self, now: Instant) -> f32 {
        if !self.has_pending() {
            self.samples.clear();
            return 0.0;
        }

        let t_s = self.to_secs(now);
        let max_delay_s = SCROLL_MAX_DELAY.as_secs_f64();

        // Measure any underrun lag while within an active scroll burst.
        if let Some(last_push) = self.last_push_s {
            let since_push = t_s - last_push;
            if since_push > self.delay_s && since_push <= SCROLL_GAP.as_secs_f64() {
                self.peak.record(t_s, since_push.min(max_delay_s));
            }
        }

        // Adapt delay: rise promptly to absorb jitter spikes, ease down by EASE when calm.
        let peak_target = self.peak.max(t_s).clamp(NOMINAL_60HZ_SECS, max_delay_s);
        if peak_target > self.delay_s {
            self.delay_s = peak_target;
        } else {
            self.delay_s += (peak_target - self.delay_s) * SCROLL_EASE;
        }

        // Keep evaluation time monotonic so delay increases never reverse scroll direction.
        let raw_eval = t_s - self.delay_s;
        let eval_s = match self.last_eval_s {
            Some(prev) => raw_eval.max(prev),
            None => raw_eval,
        };
        self.last_eval_s = Some(eval_s);

        // Drop knots strictly older than the active interpolation segment.
        while self.samples.len() >= 2 && self.samples[1].0 <= eval_s {
            self.samples.pop_front();
        }

        let pos = match (self.samples.front(), self.samples.get(1)) {
            (None, _) => self.total_in,
            (Some(&(t0, p0)), None) => {
                if eval_s >= t0 {
                    self.total_in
                } else {
                    p0
                }
            }
            (Some(&(t0, p0)), Some(&(t1, p1))) => {
                if eval_s <= t0 {
                    p0
                } else if eval_s >= t1 {
                    p1
                } else {
                    let frac = ((eval_s - t0) / (t1 - t0)).clamp(0.0, 1.0);
                    p0 + (p1 - p0) * frac
                }
            }
        };

        let delta = pos - self.emitted;
        self.emitted = pos;

        // Once evaluation catches up to the final knot, snap to exact `total_in` to avoid
        // floating-point dust and clear the queue cleanly.
        if let Some(&(last_t, _)) = self.samples.back()
            && eval_s >= last_t
        {
            let tail = self.total_in - self.emitted;
            self.emitted = self.total_in;
            self.samples.clear();
            return (delta + tail) as f32;
        }

        delta as f32
    }

    /// Immediately drains all remaining pending scroll delta before clicks or keystrokes
    /// so non-scroll input never overtakes queued scroll motion.
    pub fn flush(&mut self) -> f32 {
        let remaining = self.total_in - self.emitted;
        self.emitted = self.total_in;
        self.samples.clear();
        self.last_eval_s = None;
        if remaining.abs() < 1e-6 {
            0.0
        } else {
            remaining as f32
        }
    }
}

/// Returns CPU time consumed by the calling thread in nanoseconds
/// (`CLOCK_THREAD_CPUTIME_ID` via `clock_gettime_nsec_np` on macOS).
#[cfg(target_os = "macos")]
#[inline]
pub fn thread_cpu_ns() -> u64 {
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock_id: libc::clockid_t) -> u64;
    }
    // SAFETY: `clock_gettime_nsec_np` with `CLOCK_THREAD_CPUTIME_ID` is a read-only
    // macOS libSystem commpage query returning thread CPU nanoseconds.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_THREAD_CPUTIME_ID) }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[inline]
pub fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid mutable `timespec` pointer.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    if rc == 0 && ts.tv_sec >= 0 && ts.tv_nsec >= 0 {
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    } else {
        0
    }
}

#[cfg(not(unix))]
#[inline]
pub fn thread_cpu_ns() -> u64 {
    0
}

const TELEMETRY_WINDOW: usize = 64;

/// Rolling per-pane rendering and thread-CPU telemetry (Tern `lib/window/src/perf.rs` port).
#[derive(Debug, Clone)]
pub struct PerfTelemetry {
    pub frames: u64,
    pub row_cache_hits: u64,
    pub row_cache_misses: u64,
    pub full_rebuilds: u64,
    pub sprite_quads_drawn: u64,
    pub last_prepaint_cpu_us: u64,
    pub avg_prepaint_cpu_us: f64,
    recent_cpu_ns: [u64; TELEMETRY_WINDOW],
    recent_count: usize,
    recent_idx: usize,
    recent_sum_ns: u64,
}

impl Default for PerfTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfTelemetry {
    pub fn new() -> Self {
        Self {
            frames: 0,
            row_cache_hits: 0,
            row_cache_misses: 0,
            full_rebuilds: 0,
            sprite_quads_drawn: 0,
            last_prepaint_cpu_us: 0,
            avg_prepaint_cpu_us: 0.0,
            recent_cpu_ns: [0; TELEMETRY_WINDOW],
            recent_count: 0,
            recent_idx: 0,
            recent_sum_ns: 0,
        }
    }

    pub fn record_prepaint(
        &mut self,
        row_hits: u64,
        row_misses: u64,
        full_rebuild: bool,
        sprite_quads: u64,
        cpu_ns: u64,
    ) {
        self.frames = self.frames.saturating_add(1);
        self.row_cache_hits = self.row_cache_hits.saturating_add(row_hits);
        self.row_cache_misses = self.row_cache_misses.saturating_add(row_misses);
        if full_rebuild {
            self.full_rebuilds = self.full_rebuilds.saturating_add(1);
        }
        self.sprite_quads_drawn = self.sprite_quads_drawn.saturating_add(sprite_quads);
        self.last_prepaint_cpu_us = cpu_ns / 1_000;

        if self.recent_count == TELEMETRY_WINDOW {
            self.recent_sum_ns = self
                .recent_sum_ns
                .saturating_sub(self.recent_cpu_ns[self.recent_idx]);
        } else {
            self.recent_count += 1;
        }
        self.recent_cpu_ns[self.recent_idx] = cpu_ns;
        self.recent_sum_ns = self.recent_sum_ns.saturating_add(cpu_ns);
        self.recent_idx = (self.recent_idx + 1) % TELEMETRY_WINDOW;
        self.avg_prepaint_cpu_us =
            (self.recent_sum_ns as f64) / (self.recent_count as f64 * 1_000.0);
    }

    #[allow(dead_code)]
    pub fn cache_hit_rate(&self) -> f64 {
        let total = self.row_cache_hits.saturating_add(self.row_cache_misses);
        if total == 0 {
            1.0
        } else {
            self.row_cache_hits as f64 / total as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pacer_120_to_60_to_30_and_occluded_transitions() {
        let t0 = Instant::now();
        let mut pacer = FramePacer::new_at(t0);

        // Within 1000ms input-hold: 120 Hz (8ms) when visible, active, not occluded.
        assert_eq!(
            pacer.coalesce_interval_at(t0 + Duration::from_millis(500), true, true, true, false, false),
            Some(CADENCE_120HZ)
        );
        // Even in low-power or unfocused split, recent input stays snappy for 1000ms.
        assert_eq!(
            pacer.coalesce_interval_at(t0 + Duration::from_millis(999), true, true, false, false, true),
            Some(CADENCE_120HZ)
        );

        // After 1000ms without input on AC power & focused: 60 Hz (16ms).
        let after_hold = t0 + Duration::from_millis(1001);
        assert_eq!(
            pacer.coalesce_interval_at(after_hold, true, true, true, false, false),
            Some(CADENCE_60HZ)
        );

        // Low Power Mode after hold: 30 Hz (33ms).
        assert_eq!(
            pacer.coalesce_interval_at(after_hold, true, true, true, false, true),
            Some(CADENCE_30HZ)
        );

        // Unfocused pane after hold: 30 Hz (33ms).
        assert_eq!(
            pacer.coalesce_interval_at(after_hold, true, true, false, false, false),
            Some(CADENCE_30HZ)
        );

        // Inactive window (visible, unoccluded): 4 Hz (250ms).
        assert_eq!(
            pacer.coalesce_interval_at(t0 + Duration::from_millis(100), true, false, true, false, false),
            Some(CADENCE_BACKGROUND)
        );

        // Hidden tab or occluded window: None (skip repaints completely).
        assert_eq!(
            pacer.coalesce_interval_at(t0 + Duration::from_millis(10), false, true, true, false, false),
            None
        );
        assert_eq!(
            pacer.coalesce_interval_at(t0 + Duration::from_millis(10), true, true, true, true, false),
            None
        );

        // New input restores 120 Hz immediately.
        pacer.note_input_at(after_hold);
        assert_eq!(
            pacer.coalesce_interval_at(after_hold + Duration::from_millis(10), true, true, true, false, true),
            Some(CADENCE_120HZ)
        );
    }

    #[test]
    fn frame_pacer_pauses_cursor_blink_after_10s_idle_and_resumes_on_input() {
        let t0 = Instant::now();
        let mut pacer = FramePacer::new_at(t0);
        assert!(pacer.should_blink_at(t0 + Duration::from_secs(9)));
        assert!(!pacer.should_blink_at(t0 + Duration::from_secs(10)));
        assert!(!pacer.should_blink_at(t0 + Duration::from_secs(30)));

        let t1 = t0 + Duration::from_secs(30);
        pacer.note_focus_at(t1);
        assert!(pacer.should_blink_at(t1 + Duration::from_secs(1)));
        assert!(!pacer.should_blink_at(t1 + Duration::from_secs(11)));
    }

    #[test]
    fn scroll_resampler_smooths_60hz_input_onto_120hz_frames_with_zero_loss() {
        let t0 = Instant::now();
        let mut resampler = ScrollResampler::new();

        // Feed 12 events at 60 Hz (every 16.666ms), +20px each = +240px total.
        let total_pushed = 12.0 * 20.0;
        let frame_step_us = 8_333u64; // 120 Hz
        let mut total_emitted = 0.0f64;
        let mut nonzero_mid_frames = 0usize;
        let mut max_frame_delta = 0.0f32;

        // Run for 35 frames (~292ms) so the entire momentum stream drains smoothly.
        for f in 0..35u64 {
            let now = t0 + Duration::from_micros(f * frame_step_us);
            if f % 2 == 0 && (f / 2) < 12 {
                resampler.push(now, 20.0);
            }
            let d = resampler.sample(now);
            assert!(
                d >= -1e-4,
                "monotonic scroll reversed at frame {f}: delta={d}"
            );
            if f >= 2 && f <= 22 && d > 1.0 {
                nonzero_mid_frames += 1;
                max_frame_delta = max_frame_delta.max(d);
            }
            total_emitted += d as f64;
        }

        // Total scroll delta conserved with zero loss.
        assert!(
            (total_emitted - total_pushed).abs() < 1e-3,
            "lost scroll delta: pushed={total_pushed}, emitted={total_emitted}"
        );
        assert!(!resampler.has_pending());
        // Should emit on BOTH even and odd 120 Hz frames (not alternate 20/0/20/0!).
        assert!(
            nonzero_mid_frames >= 18,
            "expected smooth 120 Hz emission, got only {nonzero_mid_frames} active frames"
        );
        assert!(
            max_frame_delta < 14.0,
            "expected ~10px per 120 Hz frame (not 20px judder), got max={max_frame_delta}"
        );
    }

    #[test]
    fn scroll_resampler_flush_drains_exact_remaining_delta() {
        let t0 = Instant::now();
        let mut resampler = ScrollResampler::new();
        resampler.push(t0, 30.0);
        resampler.push(t0 + Duration::from_millis(16), 45.0);
        let partial = resampler.sample(t0 + Duration::from_millis(20));
        assert!(resampler.has_pending());
        let flushed = resampler.flush();
        assert!(!resampler.has_pending());
        assert!(
            ((partial + flushed) - 75.0).abs() < 1e-3,
            "partial ({partial}) + flushed ({flushed}) != 75.0"
        );
        assert_eq!(resampler.flush(), 0.0);
    }

    #[test]
    fn scroll_resampler_adapts_to_jitter_and_preserves_negative_scroll() {
        let t0 = Instant::now();
        let mut resampler = ScrollResampler::new();

        // Jittered 60 Hz negative (scroll-down) events: 0, 14, 36, 51, 74, 90 ms (max dt = 23ms).
        let push_times_ms = [0u64, 14, 36, 51, 74, 90];
        let mut push_idx = 0usize;
        let mut total_emitted = 0.0f64;

        for f in 0..35u64 {
            let t_ms = (f * 8_333) / 1_000;
            let now = t0 + Duration::from_micros(f * 8_333);
            while push_idx < push_times_ms.len() && push_times_ms[push_idx] <= t_ms {
                resampler.push(t0 + Duration::from_millis(push_times_ms[push_idx]), -18.0);
                push_idx += 1;
            }
            let d = resampler.sample(now);
            assert!(d <= 1e-4, "negative scroll reversed at frame {f}: {d}");
            total_emitted += d as f64;
        }

        assert!(resampler.current_delay() <= SCROLL_MAX_DELAY);
        assert!(resampler.current_delay() >= Duration::from_millis(20));
        let expected = -(push_times_ms.len() as f64) * 18.0;
        assert!(
            (total_emitted - expected).abs() < 1e-3,
            "jittered negative scroll delta mismatch: expected {expected}, got {total_emitted}"
        );
        assert!(!resampler.has_pending());
    }

    #[test]
    fn perf_telemetry_tracks_counters_and_thread_cpu_monotonic() {
        let cpu0 = thread_cpu_ns();
        let mut acc = 0u64;
        for i in 0..10_000u64 {
            acc = acc.wrapping_add(i.wrapping_mul(31));
        }
        std::hint::black_box(acc);
        let cpu1 = thread_cpu_ns();
        assert!(cpu1 >= cpu0, "thread_cpu_ns went backwards: {cpu0} -> {cpu1}");

        let mut tel = PerfTelemetry::new();
        tel.record_prepaint(0, 30, true, 12, 120_000);
        tel.record_prepaint(29, 1, false, 12, 20_000);
        tel.record_prepaint(30, 0, false, 12, 10_000);

        assert_eq!(tel.frames, 3);
        assert_eq!(tel.row_cache_hits, 59);
        assert_eq!(tel.row_cache_misses, 31);
        assert_eq!(tel.full_rebuilds, 1);
        assert_eq!(tel.sprite_quads_drawn, 36);
        assert_eq!(tel.last_prepaint_cpu_us, 10);
        assert!((tel.avg_prepaint_cpu_us - 50.0).abs() < 1e-3);
        assert!((tel.cache_hit_rate() - (59.0 / 90.0)).abs() < 1e-5);
    }
}
