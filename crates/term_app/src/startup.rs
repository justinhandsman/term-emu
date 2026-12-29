//! Parallel startup warmup pipeline & launch timeline instrumentation (#6).
//!
//! Inspired by Tern (`lib/window/src/boot.rs`, `lib/text/src/backend/coretext/`,
//! `lib/login/src/env.rs`, `lib/window/src/perf.rs`):
//! - Overlaps macOS CoreText font-family enumeration & glyph-drawing init with app boot.
//! - Captures login-shell `PATH` asynchronously so GUI launch never stalls on `.zshrc`.
//! - Records monotonic launch milestones (`main`, `settings`, `window`, `first_frame`)
//!   accessible via `launch_timeline_summary()`.

use parking_lot::Mutex;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

struct LaunchClock {
    origin: Instant,
    marks: Mutex<Vec<(&'static str, Duration)>>,
}

static LAUNCH_CLOCK: OnceLock<LaunchClock> = OnceLock::new();
static LOGIN_PATH: OnceLock<Option<String>> = OnceLock::new();
static WARMUP_STARTED: OnceLock<()> = OnceLock::new();

/// Records a named monotonic milestone relative to the earliest `launch_mark` call.
pub fn launch_mark(name: &'static str) {
    let clock = LAUNCH_CLOCK.get_or_init(|| LaunchClock {
        origin: Instant::now(),
        marks: Mutex::new(Vec::with_capacity(16)),
    });
    let elapsed = clock.origin.elapsed();
    let mut marks = clock.marks.lock();
    if marks.len() < 32 {
        marks.push((name, elapsed));
    }
}

/// Returns recorded `(milestone, elapsed_ms)` pairs for diagnostics / benchmarks.
#[allow(dead_code)]
pub fn launch_timeline_ms() -> Vec<(&'static str, f64)> {
    let Some(clock) = LAUNCH_CLOCK.get() else {
        return Vec::new();
    };
    clock
        .marks
        .lock()
        .iter()
        .map(|(name, d)| (*name, d.as_secs_f64() * 1000.0))
        .collect()
}

/// Returns the asynchronously captured login-shell `PATH` if ready.
#[allow(dead_code)]
pub fn cached_login_path() -> Option<&'static str> {
    LOGIN_PATH.get().and_then(|opt| opt.as_deref())
}

/// Spawns parallel background warmups right at the start of `main()` so CoreText,
/// font-family IPC, and login-shell `PATH` cold-start overlap with GPUI app boot.
pub fn spawn_background_warmups() {
    if WARMUP_STARTED.set(()).is_err() {
        return;
    }

    // 1. macOS CoreText family enumeration + single-glyph rasterization warmup.
    #[cfg(target_os = "macos")]
    {
        let _ = std::thread::Builder::new()
            .name("termemu-coretext-warm".to_string())
            .spawn(|| {
                warm_macos_coretext();
                launch_mark("coretext_warm");
            });
    }

    // 2. Non-blocking login-shell PATH probe (never blocks GUI boot on slow .zshrc).
    let _ = std::thread::Builder::new()
        .name("termemu-login-path".to_string())
        .spawn(|| {
            let captured = probe_login_shell_path();
            let _ = LOGIN_PATH.set(captured);
            launch_mark("login_path_warm");
        });

    // 3. Pre-warm git executable path / config cache off the UI thread.
    let _ = std::thread::Builder::new()
        .name("termemu-env-warm".to_string())
        .spawn(|| {
            let _ = term_core::resolve_omp_binary(None);
            launch_mark("env_warm");
        });
}

#[cfg(target_os = "macos")]
fn warm_macos_coretext() {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_text::font::new_from_name;
    use core_text::font_collection::create_for_all_families;
    use core_text::font_manager::copy_available_font_family_names;

    // Warm the macOS font-server IPC list used during monospace font matching.
    let _families = copy_available_font_family_names();
    let _collection = create_for_all_families();

    // Warm CoreText glyph lookup & metrics path on default system monospace font.
    if let Ok(font) = new_from_name("Menlo", 13.0) {
        let mut glyph: u16 = 0;
        let ch: [u16; 1] = [b'H' as u16];
        // SAFETY: Both `ch` and `glyph` are valid 1-element buffers matching count = 1.
        unsafe {
            let _ = font.get_glyphs_for_characters(ch.as_ptr(), &mut glyph as *mut _, 1);
        }
        let _ = font.ascent();
        let _ = font.descent();
        let _ = CFString::new("H").as_CFTypeRef();
    }
}

fn probe_login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty() && PathBuf::from(s).is_file())
        .unwrap_or_else(|| "/bin/zsh".to_string());
    let output = Command::new(shell)
        .args(["-l", "-c", "printf '%s' \"$PATH\""])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() { None } else { Some(path) }
}

/// Returns `true` when the window can safely use `WindowBackgroundAppearance::Opaque`
/// so macOS WindowServer skips desktop alpha-blending behind the swapchain.
pub fn prefers_opaque_backdrop(settings: &term_core::AppSettings) -> bool {
    matches!(settings.window_material, term_core::WindowMaterial::Solid)
        || (matches!(settings.window_material, term_core::WindowMaterial::Clear)
            && settings.window_opacity >= 0.995)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_marks_record_monotonically() {
        launch_mark("test_start");
        launch_mark("test_end");
        let marks = launch_timeline_ms();
        assert!(marks.len() >= 2);
        let first = marks.iter().find(|(n, _)| *n == "test_start").unwrap().1;
        let second = marks.iter().find(|(n, _)| *n == "test_end").unwrap().1;
        assert!(second >= first);
    }

    #[test]
    fn opaque_backdrop_fast_path_triggers_for_solid_or_full_opacity_clear() {
        let mut s = term_core::AppSettings::default();
        s.window_material = term_core::WindowMaterial::Solid;
        assert!(prefers_opaque_backdrop(&s));

        s.window_material = term_core::WindowMaterial::Clear;
        s.window_opacity = 1.0;
        assert!(prefers_opaque_backdrop(&s));

        s.window_opacity = 0.85;
        assert!(!prefers_opaque_backdrop(&s));
    }
}
