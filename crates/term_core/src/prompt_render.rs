use crate::settings::{
    PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill, PromptFrame,
    PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape,
    TerminalPromptSettings,
};
use crate::workspace::detect_git_context;
use anyhow::{Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PROMPT_CONFIG_BYTES: u64 = 64 * 1024;
const LEADER_DOT_RGB: Rgb = Rgb(74, 78, 90);
const ERROR_CORAL_RGB: Rgb = Rgb(248, 113, 113);
const OS_TEXT_RGB: Rgb = Rgb(226, 232, 240);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

impl Rgb {
    #[inline]
    const fn to_tuple(self) -> (u8, u8, u8) {
        (self.0, self.1, self.2)
    }

    #[inline]
    const fn from_tuple(t: (u8, u8, u8)) -> Self {
        Self(t.0, t.1, t.2)
    }
}

/// Active app theme colors passed into prompt palette resolution so the `Tern` scheme
/// (and light-mode foregrounds/leaders) adapt automatically to dark and light themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptThemeAccents {
    pub is_dark: bool,
    pub bg: (u8, u8, u8),
    pub fg: (u8, u8, u8),
    pub accent: (u8, u8, u8),
    pub success: (u8, u8, u8),
    pub warning: (u8, u8, u8),
    pub danger: (u8, u8, u8),
    pub info: (u8, u8, u8),
    pub muted: (u8, u8, u8),
}

/// Canonical RGB palette for a `PromptColorScheme`, shared between the Settings live preview
/// and the real terminal ANSI / zero-fork zsh prompt renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptSchemePalette {
    pub dir_bg: (u8, u8, u8),
    pub dir_fg: (u8, u8, u8),
    pub git_bg: (u8, u8, u8),
    pub git_fg: (u8, u8, u8),
    pub dur_bg: (u8, u8, u8),
    pub dur_fg: (u8, u8, u8),
    pub lang_bg: (u8, u8, u8),
    pub lang_fg: (u8, u8, u8),
    pub accent_fg: (u8, u8, u8),
    pub ok_fg: (u8, u8, u8),
    pub err_fg: (u8, u8, u8),
    pub muted_fg: (u8, u8, u8),
    pub leader_fg: (u8, u8, u8),
    pub os_fg: (u8, u8, u8),
}

#[derive(Debug, Clone, Copy)]
struct AnsiPalette {
    dir_bg: Rgb,
    dir_fg: Rgb,
    dir_text: Rgb,
    git_bg: Rgb,
    git_fg: Rgb,
    git_text: Rgb,
    dur_bg: Rgb,
    dur_fg: Rgb,
    dur_text: Rgb,
    meta_bg: Rgb,
    meta_fg: Rgb,
    meta_text: Rgb,
    accent: Rgb,
    ok: Rgb,
    muted: Rgb,
    error: Rgb,
    leader: Rgb,
    os_text: Rgb,
}

fn srgb_channel_linear(c: u8) -> f32 {
    let s = c as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(rgb: (u8, u8, u8)) -> f32 {
    0.2126 * srgb_channel_linear(rgb.0)
        + 0.7152 * srgb_channel_linear(rgb.1)
        + 0.0722 * srgb_channel_linear(rgb.2)
}

fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn blend_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f32 * inv + y as f32 * t).round()).clamp(0.0, 255.0) as u8
    };
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

fn pick_contrast_fg(
    bg: (u8, u8, u8),
    light_ink: (u8, u8, u8),
    dark_ink: (u8, u8, u8),
) -> (u8, u8, u8) {
    if contrast_ratio(bg, light_ink) >= contrast_ratio(bg, dark_ink) {
        light_ink
    } else {
        dark_ink
    }
}

fn ensure_contrast(
    color: (u8, u8, u8),
    surface: (u8, u8, u8),
    is_dark_surface: bool,
    min_ratio: f32,
) -> (u8, u8, u8) {
    if contrast_ratio(color, surface) >= min_ratio {
        return color;
    }
    let target = if is_dark_surface {
        (248, 250, 252)
    } else {
        (15, 23, 42)
    };
    for step in 1..=10 {
        let candidate = blend_rgb(color, target, step as f32 * 0.1);
        if contrast_ratio(candidate, surface) >= min_ratio {
            return candidate;
        }
    }
    target
}

fn ansi_palette(
    scheme: PromptColorScheme,
    theme_accents: Option<PromptThemeAccents>,
) -> AnsiPalette {
    if scheme == PromptColorScheme::Tern
        && let Some(ta) = theme_accents
    {
        if ta.is_dark {
            let dir_bg = blend_rgb(ta.accent, ta.bg, 0.12);
            let dir_fg = pick_contrast_fg(dir_bg, (248, 250, 252), (15, 23, 42));
            let git_bg = blend_rgb(ta.success, ta.bg, 0.15);
            let git_fg = pick_contrast_fg(git_bg, (248, 250, 252), (5, 46, 22));
            let dur_bg = blend_rgb(ta.warning, ta.bg, 0.15);
            let dur_fg = pick_contrast_fg(dur_bg, (248, 250, 252), (28, 25, 23));
            let meta_bg = blend_rgb(ta.bg, ta.fg, 0.16);
            let meta_fg = ensure_contrast(blend_rgb(ta.fg, ta.muted, 0.2), meta_bg, true, 4.5);

            let dir_text = ensure_contrast(ta.accent, ta.bg, true, 4.5);
            let git_text = ensure_contrast(ta.success, ta.bg, true, 4.5);
            let dur_text = ensure_contrast(ta.warning, ta.bg, true, 4.5);
            let meta_text = ensure_contrast(blend_rgb(ta.fg, ta.muted, 0.3), ta.bg, true, 4.5);
            let accent = ensure_contrast(ta.info, ta.bg, true, 4.5);
            let ok = ensure_contrast(ta.success, ta.bg, true, 4.5);
            let error = ensure_contrast(ta.danger, ta.bg, true, 4.5);
            let muted = ensure_contrast(ta.muted, ta.bg, true, 3.0);
            let leader = blend_rgb(ta.bg, ta.muted, 0.45);
            let os_text = ensure_contrast(ta.fg, ta.bg, true, 4.5);

            return AnsiPalette {
                dir_bg: Rgb::from_tuple(dir_bg),
                dir_fg: Rgb::from_tuple(dir_fg),
                dir_text: Rgb::from_tuple(dir_text),
                git_bg: Rgb::from_tuple(git_bg),
                git_fg: Rgb::from_tuple(git_fg),
                git_text: Rgb::from_tuple(git_text),
                dur_bg: Rgb::from_tuple(dur_bg),
                dur_fg: Rgb::from_tuple(dur_fg),
                dur_text: Rgb::from_tuple(dur_text),
                meta_bg: Rgb::from_tuple(meta_bg),
                meta_fg: Rgb::from_tuple(meta_fg),
                meta_text: Rgb::from_tuple(meta_text),
                accent: Rgb::from_tuple(accent),
                ok: Rgb::from_tuple(ok),
                muted: Rgb::from_tuple(muted),
                error: Rgb::from_tuple(error),
                leader: Rgb::from_tuple(leader),
                os_text: Rgb::from_tuple(os_text),
            };
        } else {
            // Light theme: soft tinted segment chips with deep high-contrast inks
            // so segments, OS glyph, and dot leader stay crisp on bright canvases.
            let dir_bg = blend_rgb(ta.bg, ta.accent, 0.20);
            let dir_fg = ensure_contrast(blend_rgb(ta.accent, ta.fg, 0.35), dir_bg, false, 5.0);
            let git_bg = blend_rgb(ta.bg, ta.success, 0.20);
            let git_fg = ensure_contrast(blend_rgb(ta.success, ta.fg, 0.35), git_bg, false, 5.0);
            let dur_bg = blend_rgb(ta.bg, ta.warning, 0.24);
            let dur_fg = ensure_contrast(blend_rgb(ta.warning, ta.fg, 0.45), dur_bg, false, 5.0);
            let meta_bg = blend_rgb(ta.bg, ta.fg, 0.09);
            let meta_fg = ensure_contrast(blend_rgb(ta.muted, ta.fg, 0.35), meta_bg, false, 4.5);

            let dir_text = ensure_contrast(ta.accent, ta.bg, false, 4.5);
            let git_text = ensure_contrast(ta.success, ta.bg, false, 4.5);
            let dur_text = ensure_contrast(ta.warning, ta.bg, false, 4.5);
            let meta_text = ensure_contrast(ta.muted, ta.bg, false, 4.5);
            let accent = ensure_contrast(ta.accent, ta.bg, false, 4.5);
            let ok = ensure_contrast(ta.success, ta.bg, false, 4.5);
            let error = ensure_contrast(ta.danger, ta.bg, false, 4.5);
            let muted = ensure_contrast(ta.muted, ta.bg, false, 3.5);
            let leader = blend_rgb(ta.bg, ta.muted, 0.42);
            let os_text = ensure_contrast(ta.fg, ta.bg, false, 4.5);

            return AnsiPalette {
                dir_bg: Rgb::from_tuple(dir_bg),
                dir_fg: Rgb::from_tuple(dir_fg),
                dir_text: Rgb::from_tuple(dir_text),
                git_bg: Rgb::from_tuple(git_bg),
                git_fg: Rgb::from_tuple(git_fg),
                git_text: Rgb::from_tuple(git_text),
                dur_bg: Rgb::from_tuple(dur_bg),
                dur_fg: Rgb::from_tuple(dur_fg),
                dur_text: Rgb::from_tuple(dur_text),
                meta_bg: Rgb::from_tuple(meta_bg),
                meta_fg: Rgb::from_tuple(meta_fg),
                meta_text: Rgb::from_tuple(meta_text),
                accent: Rgb::from_tuple(accent),
                ok: Rgb::from_tuple(ok),
                muted: Rgb::from_tuple(muted),
                error: Rgb::from_tuple(error),
                leader: Rgb::from_tuple(leader),
                os_text: Rgb::from_tuple(os_text),
            };
        }
    }

    let mut pal = match scheme {
        PromptColorScheme::Tern => AnsiPalette {
            dir_bg: Rgb(0x25, 0x63, 0xEB),
            dir_fg: Rgb(0xF8, 0xFA, 0xFC),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x16, 0xA3, 0x4A),
            git_fg: Rgb(0x05, 0x2E, 0x16),
            git_text: Rgb(0x4A, 0xDE, 0x80),
            dur_bg: Rgb(0xD9, 0x77, 0x06),
            dur_fg: Rgb(0x1C, 0x19, 0x17),
            dur_text: Rgb(0xFB, 0xBF, 0x24),
            meta_bg: Rgb(0x33, 0x41, 0x55),
            meta_fg: Rgb(0xCB, 0xD5, 0xE1),
            meta_text: Rgb(0xCB, 0xD5, 0xE1),
            accent: Rgb(0x38, 0xBD, 0xF8),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Classic => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x60, 0xA5, 0xFA),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x1F, 0x29, 0x37),
            git_fg: Rgb(0x4A, 0xDE, 0x80),
            git_text: Rgb(0x4A, 0xDE, 0x80),
            dur_bg: Rgb(0x1F, 0x29, 0x37),
            dur_fg: Rgb(0xFB, 0xBF, 0x24),
            dur_text: Rgb(0xFB, 0xBF, 0x24),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x94, 0xA3, 0xB8),
            meta_text: Rgb(0x94, 0xA3, 0xB8),
            accent: Rgb(0x4A, 0xDE, 0x80),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Rainbow => AnsiPalette {
            dir_bg: Rgb(0x02, 0x84, 0xC7),
            dir_fg: Rgb(0xFF, 0xFF, 0xFF),
            dir_text: Rgb(0x38, 0xBD, 0xF8),
            git_bg: Rgb(0x65, 0xA3, 0x0D),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xA3, 0xE6, 0x35),
            dur_bg: Rgb(0xEA, 0x58, 0x0C),
            dur_fg: Rgb(0xFF, 0xFF, 0xFF),
            dur_text: Rgb(0xFB, 0x92, 0x3C),
            meta_bg: Rgb(0x7C, 0x3A, 0xED),
            meta_fg: Rgb(0xF5, 0xF3, 0xFF),
            meta_text: Rgb(0xC4, 0xB5, 0xFD),
            accent: Rgb(0x22, 0xC5, 0x5E),
            ok: Rgb(0x22, 0xC5, 0x5E),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Lean => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x38, 0xBD, 0xF8),
            dir_text: Rgb(0x38, 0xBD, 0xF8),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0x94, 0xA3, 0xB8),
            git_text: Rgb(0x94, 0xA3, 0xB8),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xEA, 0xB3, 0x08),
            dur_text: Rgb(0xEA, 0xB3, 0x08),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x64, 0x74, 0x8B),
            meta_text: Rgb(0x94, 0xA3, 0xB8),
            accent: Rgb(0xA8, 0x55, 0xF7),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Pure => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x3B, 0x82, 0xF6),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0x6B, 0x72, 0x80),
            git_text: Rgb(0x9C, 0xA3, 0xAF),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xF5, 0x9E, 0x0B),
            dur_text: Rgb(0xF5, 0x9E, 0x0B),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x9C, 0xA3, 0xAF),
            meta_text: Rgb(0x9C, 0xA3, 0xAF),
            accent: Rgb(0xEC, 0x48, 0x99),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x6B, 0x72, 0x80),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Starship => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x22, 0xD3, 0xEE),
            dir_text: Rgb(0x22, 0xD3, 0xEE),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0xC0, 0x84, 0xFC),
            git_text: Rgb(0xC0, 0x84, 0xFC),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xFA, 0xCC, 0x15),
            dur_text: Rgb(0xFA, 0xCC, 0x15),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x4A, 0xDE, 0x80),
            meta_text: Rgb(0x4A, 0xDE, 0x80),
            accent: Rgb(0x4A, 0xDE, 0x80),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Agnoster => AnsiPalette {
            dir_bg: Rgb(0x1D, 0x4E, 0xD8),
            dir_fg: Rgb(0xF8, 0xFA, 0xFC),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0xEA, 0xB3, 0x08),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xFA, 0xCC, 0x15),
            dur_bg: Rgb(0x47, 0x55, 0x69),
            dur_fg: Rgb(0xF8, 0xFA, 0xFC),
            dur_text: Rgb(0xCB, 0xD5, 0xE1),
            meta_bg: Rgb(0x33, 0x41, 0x55),
            meta_fg: Rgb(0xE2, 0xE8, 0xF0),
            meta_text: Rgb(0xE2, 0xE8, 0xF0),
            accent: Rgb(0xF8, 0xFA, 0xFC),
            ok: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Catppuccin => AnsiPalette {
            dir_bg: Rgb(0xF3, 0x8B, 0xA8),
            dir_fg: Rgb(0x11, 0x11, 0x1B),
            dir_text: Rgb(0xF3, 0x8B, 0xA8),
            git_bg: Rgb(0xFA, 0xB3, 0x87),
            git_fg: Rgb(0x11, 0x11, 0x1B),
            git_text: Rgb(0xFA, 0xB3, 0x87),
            dur_bg: Rgb(0xA6, 0xE3, 0xA1),
            dur_fg: Rgb(0x11, 0x11, 0x1B),
            dur_text: Rgb(0xA6, 0xE3, 0xA1),
            meta_bg: Rgb(0x89, 0xB4, 0xFA),
            meta_fg: Rgb(0x11, 0x11, 0x1B),
            meta_text: Rgb(0x89, 0xB4, 0xFA),
            accent: Rgb(0xCB, 0xA6, 0xF7),
            ok: Rgb(0xA6, 0xE3, 0xA1),
            muted: Rgb(0x7F, 0x84, 0x9C),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Gruvbox => AnsiPalette {
            dir_bg: Rgb(0xD6, 0x5D, 0x0E),
            dir_fg: Rgb(0xFB, 0xF1, 0xC7),
            dir_text: Rgb(0xFE, 0x80, 0x19),
            git_bg: Rgb(0xD7, 0x99, 0x21),
            git_fg: Rgb(0x28, 0x28, 0x28),
            git_text: Rgb(0xFA, 0xBD, 0x2F),
            dur_bg: Rgb(0x68, 0x9D, 0x6A),
            dur_fg: Rgb(0xFB, 0xF1, 0xC7),
            dur_text: Rgb(0x8E, 0xC0, 0x7C),
            meta_bg: Rgb(0x45, 0x85, 0x88),
            meta_fg: Rgb(0xFB, 0xF1, 0xC7),
            meta_text: Rgb(0x83, 0xA5, 0x98),
            accent: Rgb(0xB8, 0xBB, 0x26),
            ok: Rgb(0xB8, 0xBB, 0x26),
            muted: Rgb(0x92, 0x83, 0x74),
            error: Rgb(0xFB, 0x49, 0x34),
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Pastel => AnsiPalette {
            dir_bg: Rgb(0x93, 0xC5, 0xFD),
            dir_fg: Rgb(0x0F, 0x17, 0x2A),
            dir_text: Rgb(0x93, 0xC5, 0xFD),
            git_bg: Rgb(0xFB, 0xCF, 0xE8),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xFB, 0xCF, 0xE8),
            dur_bg: Rgb(0xFD, 0xE6, 0x8A),
            dur_fg: Rgb(0x0F, 0x17, 0x2A),
            dur_text: Rgb(0xFD, 0xE6, 0x8A),
            meta_bg: Rgb(0xC4, 0xB5, 0xFD),
            meta_fg: Rgb(0x0F, 0x17, 0x2A),
            meta_text: Rgb(0xC4, 0xB5, 0xFD),
            accent: Rgb(0xA7, 0xF3, 0xD0),
            ok: Rgb(0x86, 0xEF, 0xAC),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::TokyoNight => AnsiPalette {
            dir_bg: Rgb(0x3D, 0x59, 0xA1),
            dir_fg: Rgb(0xC0, 0xCA, 0xF5),
            dir_text: Rgb(0x7A, 0xA2, 0xF7),
            git_bg: Rgb(0x2A, 0xC3, 0xDE),
            git_fg: Rgb(0x15, 0x16, 0x1E),
            git_text: Rgb(0x2A, 0xC3, 0xDE),
            dur_bg: Rgb(0xBB, 0x9A, 0xF7),
            dur_fg: Rgb(0x15, 0x16, 0x1E),
            dur_text: Rgb(0xBB, 0x9A, 0xF7),
            meta_bg: Rgb(0x24, 0x28, 0x3B),
            meta_fg: Rgb(0x7A, 0xA2, 0xF7),
            meta_text: Rgb(0x9A, 0xA5, 0xCE),
            accent: Rgb(0x7D, 0xCF, 0xFF),
            ok: Rgb(0x9E, 0xCE, 0x6A),
            muted: Rgb(0x56, 0x5F, 0x89),
            error: Rgb(0xF7, 0x76, 0x8E),
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Nord => AnsiPalette {
            dir_bg: Rgb(0x5E, 0x81, 0xAC),
            dir_fg: Rgb(0xEC, 0xEF, 0xF4),
            dir_text: Rgb(0x81, 0xA1, 0xC1),
            git_bg: Rgb(0x88, 0xC0, 0xD0),
            git_fg: Rgb(0x2E, 0x34, 0x40),
            git_text: Rgb(0x88, 0xC0, 0xD0),
            dur_bg: Rgb(0xA3, 0xBE, 0x8C),
            dur_fg: Rgb(0x2E, 0x34, 0x40),
            dur_text: Rgb(0xA3, 0xBE, 0x8C),
            meta_bg: Rgb(0x43, 0x4C, 0x5E),
            meta_fg: Rgb(0xD8, 0xDE, 0xE9),
            meta_text: Rgb(0xD8, 0xDE, 0xE9),
            accent: Rgb(0x88, 0xC0, 0xD0),
            ok: Rgb(0xA3, 0xBE, 0x8C),
            muted: Rgb(0x61, 0x6E, 0x88),
            error: Rgb(0xBF, 0x61, 0x6A),
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Dracula => AnsiPalette {
            dir_bg: Rgb(0xBD, 0x93, 0xF9),
            dir_fg: Rgb(0x28, 0x2A, 0x36),
            dir_text: Rgb(0xBD, 0x93, 0xF9),
            git_bg: Rgb(0xFF, 0x79, 0xC6),
            git_fg: Rgb(0x28, 0x2A, 0x36),
            git_text: Rgb(0xFF, 0x79, 0xC6),
            dur_bg: Rgb(0x50, 0xFA, 0x7B),
            dur_fg: Rgb(0x28, 0x2A, 0x36),
            dur_text: Rgb(0x50, 0xFA, 0x7B),
            meta_bg: Rgb(0x44, 0x47, 0x5A),
            meta_fg: Rgb(0xF8, 0xF8, 0xF2),
            meta_text: Rgb(0xF8, 0xF8, 0xF2),
            accent: Rgb(0x50, 0xFA, 0x7B),
            ok: Rgb(0x50, 0xFA, 0x7B),
            muted: Rgb(0x62, 0x72, 0xA4),
            error: Rgb(0xFF, 0x55, 0x55),
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
        PromptColorScheme::Monochrome => AnsiPalette {
            dir_bg: Rgb(0x3F, 0x3F, 0x46),
            dir_fg: Rgb(0xFA, 0xFA, 0xFA),
            dir_text: Rgb(0xF4, 0xF4, 0xF5),
            git_bg: Rgb(0x27, 0x27, 0x2A),
            git_fg: Rgb(0xD4, 0xD4, 0xD8),
            git_text: Rgb(0xD4, 0xD4, 0xD8),
            dur_bg: Rgb(0x27, 0x27, 0x2A),
            dur_fg: Rgb(0xA1, 0xA1, 0xAA),
            dur_text: Rgb(0xA1, 0xA1, 0xAA),
            meta_bg: Rgb(0x18, 0x18, 0x1B),
            meta_fg: Rgb(0xA1, 0xA1, 0xAA),
            meta_text: Rgb(0xA1, 0xA1, 0xAA),
            accent: Rgb(0xE4, 0xE4, 0xE7),
            ok: Rgb(0xD4, 0xD4, 0xD8),
            muted: Rgb(0x71, 0x71, 0x7A),
            error: ERROR_CORAL_RGB,
            leader: LEADER_DOT_RGB,
            os_text: OS_TEXT_RGB,
        },
    };

    if let Some(ta) = theme_accents
        && !ta.is_dark
    {
        // Keep OS glyph and leader dots legible on Light mode across all schemes.
        pal.os_text = Rgb::from_tuple(ensure_contrast(ta.fg, ta.bg, false, 4.5));
        pal.leader = Rgb::from_tuple(blend_rgb(ta.bg, ta.muted, 0.42));
    }

    pal
}

/// Returns the canonical `PromptSchemePalette` for a color scheme, dynamically adapting
/// `PromptColorScheme::Tern` (and light-mode `os_fg`/`leader_fg`) to `theme_accents` when provided.
pub fn prompt_scheme_palette(
    scheme: PromptColorScheme,
    theme_accents: Option<PromptThemeAccents>,
) -> PromptSchemePalette {
    let pal = ansi_palette(scheme, theme_accents);
    PromptSchemePalette {
        dir_bg: pal.dir_bg.to_tuple(),
        dir_fg: pal.dir_fg.to_tuple(),
        git_bg: pal.git_bg.to_tuple(),
        git_fg: pal.git_fg.to_tuple(),
        dur_bg: pal.dur_bg.to_tuple(),
        dur_fg: pal.dur_fg.to_tuple(),
        lang_bg: pal.meta_bg.to_tuple(),
        lang_fg: pal.meta_fg.to_tuple(),
        accent_fg: pal.accent.to_tuple(),
        ok_fg: pal.ok.to_tuple(),
        err_fg: pal.error.to_tuple(),
        muted_fg: pal.muted.to_tuple(),
        leader_fg: pal.leader.to_tuple(),
        os_fg: pal.os_text.to_tuple(),
    }
}

/// Canonical path to the persisted native prompt JSON config read by `--render-prompt`.
pub fn native_prompt_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("term-emu").join("native-prompt.json"))
}

/// Canonical path to the compiled zero-fork pure-zsh native prompt script.
pub fn native_prompt_zsh_script_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("term-emu").join("native-prompt.zsh"))
}

/// Atomically writes the compiled zero-fork pure-zsh prompt script to
/// `~/.config/term-emu/native-prompt.zsh`.
pub fn write_zero_fork_zsh_prompt_script(prompt: &TerminalPromptSettings) -> Result<()> {
    write_zero_fork_zsh_prompt_script_with_theme(prompt, None)
}

/// Atomically writes the compiled zero-fork pure-zsh prompt script using optional live
/// app theme accents for dynamic palette resolution.
pub fn write_zero_fork_zsh_prompt_script_with_theme(
    prompt: &TerminalPromptSettings,
    theme_accents: Option<PromptThemeAccents>,
) -> Result<()> {
    let Some(path) = native_prompt_zsh_script_path() else {
        return Ok(());
    };
    write_zero_fork_zsh_prompt_script_to_with_theme(&path, prompt, theme_accents)
}

#[cfg(test)]
fn write_zero_fork_zsh_prompt_script_to(
    path: &Path,
    prompt: &TerminalPromptSettings,
) -> Result<()> {
    write_zero_fork_zsh_prompt_script_to_with_theme(path, prompt, None)
}

fn write_zero_fork_zsh_prompt_script_to_with_theme(
    path: &Path,
    prompt: &TerminalPromptSettings,
    theme_accents: Option<PromptThemeAccents>,
) -> Result<()> {
    let content = generate_zero_fork_zsh_prompt_script_with_theme(prompt, theme_accents);
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing == content
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("native-prompt.zsh"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, &content).with_context(|| {
        format!(
            "failed to write temp native prompt script {}",
            tmp_path.display()
        )
    })?;
    std::fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to rename {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

/// Atomically writes `TerminalPromptSettings` JSON to `native_prompt_config_path()`.
pub fn write_native_prompt_config(prompt: &TerminalPromptSettings) -> Result<()> {
    let Some(path) = native_prompt_config_path() else {
        return Ok(());
    };
    write_native_prompt_config_to(&path, prompt)
}

fn write_native_prompt_config_to(path: &Path, prompt: &TerminalPromptSettings) -> Result<()> {
    let content = serde_json::to_string_pretty(prompt)
        .context("failed to serialize native prompt config")?;
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing == content
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("native-prompt.json"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, &content)
        .with_context(|| format!("failed to write temp prompt config {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to rename {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

/// Reads `TerminalPromptSettings` from `TERM_EMU_PROMPT_CONFIG` or `native_prompt_config_path()`,
/// bounded to `<= 64 KiB`, falling back to `TerminalPromptSettings::default()`.
pub fn read_native_prompt_config() -> TerminalPromptSettings {
    let path = std::env::var_os("TERM_EMU_PROMPT_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(native_prompt_config_path);
    match path {
        Some(p) => read_native_prompt_config_from(&p),
        None => TerminalPromptSettings::default(),
    }
}

fn read_native_prompt_config_from(path: &Path) -> TerminalPromptSettings {
    let Ok(file) = std::fs::File::open(path) else {
        return TerminalPromptSettings::default();
    };
    let mut buf = Vec::new();
    if file
        .take(MAX_PROMPT_CONFIG_BYTES + 1)
        .read_to_end(&mut buf)
        .is_err()
    {
        return TerminalPromptSettings::default();
    }
    if buf.len() as u64 > MAX_PROMPT_CONFIG_BYTES {
        return TerminalPromptSettings::default();
    }
    match serde_json::from_slice::<TerminalPromptSettings>(&buf) {
        Ok(mut settings) => {
            settings.sanitize();
            settings
        }
        Err(_) => TerminalPromptSettings::default(),
    }
}

/// Determines whether the built-in native inline prompt should render for the active shell.
///
/// - Disabled when `!prompt.enabled`.
/// - When `prompt.preset == PromptPreset::P10kConfig`, defers to Powerlevel10k ONLY if
///   `~/.p10k.zsh` actually exists; otherwise activates the native prompt so shells never
///   regress to macOS's default `user@host dir %`.
/// - Active for all other presets.
pub fn should_use_native_prompt(prompt: &TerminalPromptSettings, home_dir: Option<&Path>) -> bool {
    if !prompt.enabled {
        return false;
    }
    if prompt.preset == PromptPreset::P10kConfig {
        return !home_dir.is_some_and(|h| h.join(".p10k.zsh").is_file());
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRenderContext {
    pub cwd: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
    pub cols: usize,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub shell: String,
    pub host: String,
    pub user: String,
    pub git_branch: Option<String>,
    pub git_ahead: usize,
    pub git_modified: usize,
    pub git_untracked: usize,
    pub aws_profile: Option<String>,
    pub aws_region: Option<String>,
    pub gcloud_context: Option<String>,
    pub python_venv: Option<String>,
    pub node_version: Option<String>,
    pub rust_version: Option<String>,
    pub clock_hms: (u32, u32, u32),
}

impl Default for PromptRenderContext {
    fn default() -> Self {
        Self {
            cwd: PathBuf::from("."),
            home_dir: None,
            repo_root: None,
            cols: 80,
            exit_code: 0,
            duration_ms: 0,
            shell: "zsh".to_string(),
            host: "local".to_string(),
            user: "user".to_string(),
            git_branch: None,
            git_ahead: 0,
            git_modified: 0,
            git_untracked: 0,
            aws_profile: None,
            aws_region: None,
            gcloud_context: None,
            python_venv: None,
            node_version: None,
            rust_version: None,
            clock_hms: (0, 0, 0),
        }
    }
}

/// Collects fast local shell telemetry (< 3ms outside large git repos) for prompt rendering.
pub fn collect_prompt_render_context(
    cols: usize,
    exit_code: i32,
    duration_ms: u64,
    shell: String,
) -> PromptRenderContext {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home_dir = dirs::home_dir();

    let mut repo_root: Option<PathBuf> = None;
    let mut git_branch: Option<String> = None;
    let mut git_ahead: usize = 0;
    let mut git_modified: usize = 0;
    let mut git_untracked: usize = 0;

    if let Some(git_ctx) = detect_git_context(&cwd) {
        let root = git_ctx.repo_root;
        git_branch = git_ctx.branch;
        if let Ok(out) = Command::new("git")
            .args([
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "--branch",
                "--untracked-files=normal",
            ])
            .current_dir(&root)
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let (parsed_branch, ahead, modified, untracked) = parse_git_porcelain_summary(&text);
            if let Some(b) = parsed_branch {
                git_branch = Some(b);
            }
            git_ahead = ahead;
            git_modified = modified;
            git_untracked = untracked;
        }
        repo_root = Some(root);
    }

    let aws_profile = env_non_empty("AWS_PROFILE").or_else(|| env_non_empty("AWS_DEFAULT_PROFILE"));
    let aws_region = env_non_empty("AWS_REGION").or_else(|| env_non_empty("AWS_DEFAULT_REGION"));
    let gcloud_context =
        env_non_empty("CLOUDSDK_CORE_PROJECT").or_else(|| env_non_empty("GOOGLE_CLOUD_PROJECT"));

    let python_venv = detect_python_venv();
    let node_version = detect_node_version_fast(&cwd, repo_root.as_deref());
    let rust_version = detect_rust_version_fast(&cwd, repo_root.as_deref());

    let user = env_non_empty("USER")
        .or_else(|| env_non_empty("USERNAME"))
        .unwrap_or_else(|| "user".to_string());
    let host = resolve_short_hostname();
    let shell_name = normalize_shell_name(&shell);
    let clock_hms = current_local_hms();

    PromptRenderContext {
        cwd,
        home_dir,
        repo_root,
        cols: if cols == 0 { 80 } else { cols },
        exit_code,
        duration_ms,
        shell: shell_name,
        host,
        user,
        git_branch,
        git_ahead,
        git_modified,
        git_untracked,
        aws_profile,
        aws_region,
        gcloud_context,
        python_venv,
        node_version,
        rust_version,
        clock_hms,
    }
}

/// CLI entrypoint for `term_app --render-prompt --cols <N> --exit <N> --duration-ms <N> --shell <NAME>`.
pub fn run_render_prompt_cli(args: &[String]) -> String {
    let mut cols: usize = 80;
    let mut exit_code: i32 = 0;
    let mut duration_ms: u64 = 0;
    let mut shell = String::from("zsh");

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cols" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<usize>()
                    && parsed > 0
                {
                    cols = parsed;
                }
                i += 2;
            }
            "--exit" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<i32>()
                {
                    exit_code = parsed;
                }
                i += 2;
            }
            "--duration-ms" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<u64>()
                {
                    duration_ms = parsed;
                }
                i += 2;
            }
            "--shell" => {
                if let Some(val) = args.get(i + 1)
                    && !val.trim().is_empty()
                {
                    shell = val.trim().to_string();
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    let prompt = read_native_prompt_config();
    let ctx = collect_prompt_render_context(cols, exit_code, duration_ms, shell.clone());
    let wrap_zsh = normalize_shell_name(&shell) == "zsh";
    render_ansi_prompt(&prompt, &ctx, wrap_zsh)
}

#[derive(Debug, Clone)]
struct RenderedSegment {
    kind: PromptSegment,
    text: String,
    bg: Rgb,
    fg: Rgb,
    text_fg: Rgb,
    bold: bool,
}

/// Renders a Tern-style 2-line TrueColor ANSI inline prompt with exact display-column alignment.
///
/// When `wrap_zsh` is `true`, every ANSI escape sequence and OSC 133 marker is wrapped in `%{...%}`
/// and literal `%` characters in segment text are escaped as `%%` so zsh's cursor column tracking
/// stays 100% accurate.
pub fn render_ansi_prompt(
    prompt: &TerminalPromptSettings,
    ctx: &PromptRenderContext,
    wrap_zsh: bool,
) -> String {
    render_ansi_prompt_with_theme(prompt, ctx, wrap_zsh, None)
}

/// Renders a TrueColor ANSI inline prompt using optional live app theme accents for dynamic
/// palette resolution (`PromptColorScheme::Tern` and light-mode contrast).
pub fn render_ansi_prompt_with_theme(
    prompt: &TerminalPromptSettings,
    ctx: &PromptRenderContext,
    wrap_zsh: bool,
    theme_accents: Option<PromptThemeAccents>,
) -> String {
    let pal = ansi_palette(prompt.colors, theme_accents);
    let cols = if ctx.cols == 0 { 80 } else { ctx.cols };

    let mut left_items: Vec<RenderedSegment> = prompt
        .left_segments
        .iter()
        .copied()
        .filter_map(|seg| build_segment(seg, prompt, ctx, &pal))
        .collect();
    let mut right_items: Vec<RenderedSegment> = prompt
        .right_segments
        .iter()
        .copied()
        .filter_map(|seg| build_segment(seg, prompt, ctx, &pal))
        .collect();

    let (top_left, top_right, bottom_left) = match prompt.frame {
        PromptFrame::None => ("", "", ""),
        PromptFrame::Rounded => ("╭─ ", " ─╮", "╰─ "),
        PromptFrame::Square => ("┌─ ", " ─┐", "└─ "),
    };

    let frame_overhead = display_width(top_left) + display_width(top_right);
    fit_prompt_segments_to_width(
        &mut left_items,
        &mut right_items,
        prompt,
        cols,
        frame_overhead,
        !top_right.is_empty(),
    );

    let (left_ansi, left_width) = render_segment_group(&left_items, prompt, &pal, false, wrap_zsh);
    let (right_ansi, right_width) = render_segment_group(&right_items, prompt, &pal, true, wrap_zsh);

    let mut out = String::with_capacity(256);

    if prompt.blank_line {
        out.push('\n');
    }

    let has_top_line = !left_items.is_empty() || !right_items.is_empty();
    if has_top_line {
        if !top_left.is_empty() {
            push_fg(&mut out, pal.muted, wrap_zsh);
            push_text(&mut out, top_left, wrap_zsh);
            push_reset(&mut out, wrap_zsh);
        }

        out.push_str(&left_ansi);

        let has_right_side = !right_items.is_empty() || !top_right.is_empty();

        if has_right_side {
            let used = left_width + right_width + frame_overhead;
            let fill_len = cols.saturating_sub(used);
            if fill_len >= 3 {
                out.push(' ');
                push_fg(&mut out, pal.leader, wrap_zsh);
                for _ in 0..(fill_len - 2) {
                    out.push('·');
                }
                push_reset(&mut out, wrap_zsh);
                out.push(' ');
            } else if fill_len == 2 {
                out.push_str("  ");
            } else if fill_len == 1 {
                out.push(' ');
            }
        }

        out.push_str(&right_ansi);

        if !top_right.is_empty() {
            push_fg(&mut out, pal.muted, wrap_zsh);
            push_text(&mut out, top_right, wrap_zsh);
            push_reset(&mut out, wrap_zsh);
        }

        out.push('\n');
    }

    // Line 2: optional frame bottom + OSC 133;A + prompt glyph + space + OSC 133;B
    if !bottom_left.is_empty() {
        push_fg(&mut out, pal.muted, wrap_zsh);
        push_text(&mut out, bottom_left, wrap_zsh);
        push_reset(&mut out, wrap_zsh);
    }

    push_esc(&mut out, "\x1b]133;A\x07", wrap_zsh);
    let glyph = sanitize_prompt_glyph(&prompt.custom_prompt_glyph);
    let glyph_rgb = if ctx.exit_code == 0 {
        pal.accent
    } else {
        pal.error
    };
    push_fg(&mut out, glyph_rgb, wrap_zsh);
    push_text(&mut out, &glyph, wrap_zsh);
    push_reset(&mut out, wrap_zsh);
    out.push(' ');
    push_esc(&mut out, "\x1b]133;B\x07", wrap_zsh);

    out
}

fn render_segment_group(
    items: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    pal: &AnsiPalette,
    is_right: bool,
    wrap_zsh: bool,
) -> (String, usize) {
    if items.is_empty() {
        return (String::new(), 0);
    }
    let mut buf = String::new();
    let mut width: usize = 0;

    if prompt.fill == PromptFill::Blocks {
        let icons = prompt.icons;
        let last_idx = items.len() - 1;
        match prompt.shape {
            PromptShape::Square => {
                // Crisp flat block edges, tightly joined (no cap glyphs, no gap).
                for seg in items {
                    push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                    if seg.bold {
                        push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                    }
                    buf.push(' ');
                    push_text(&mut buf, &seg.text, wrap_zsh);
                    buf.push(' ');
                    push_reset(&mut buf, wrap_zsh);
                    width += display_width(&seg.text) + 2;
                }
            }
            PromptShape::Chips => {
                // Separated half-block-edged chips with a 1-space gap between segments.
                for (idx, seg) in items.iter().enumerate() {
                    if idx > 0 {
                        buf.push(' ');
                        width += 1;
                    }
                    push_fg(&mut buf, seg.bg, wrap_zsh);
                    push_text(&mut buf, "▐", wrap_zsh);
                    push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                    if seg.bold {
                        push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                    }
                    push_text(&mut buf, &seg.text, wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    push_fg(&mut buf, seg.bg, wrap_zsh);
                    push_text(&mut buf, "▌", wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += display_width(&seg.text) + 2;
                }
            }
            PromptShape::Rounded => {
                if icons {
                    // Continuous bar with semicircle outer caps & curved interior seams.
                    push_fg(&mut buf, items[0].bg, wrap_zsh);
                    push_text(&mut buf, "\u{E0B6}", wrap_zsh);
                    width += 1;
                    for (idx, seg) in items.iter().enumerate() {
                        if idx > 0 {
                            let prev = &items[idx - 1];
                            if is_right {
                                push_bg_fg(&mut buf, prev.bg, seg.bg, wrap_zsh);
                                push_text(&mut buf, "\u{E0B6}", wrap_zsh);
                            } else {
                                push_bg_fg(&mut buf, seg.bg, prev.bg, wrap_zsh);
                                push_text(&mut buf, "\u{E0B4}", wrap_zsh);
                            }
                            width += 1;
                        }
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    }
                    push_fg(&mut buf, items[last_idx].bg, wrap_zsh);
                    push_text(&mut buf, "\u{E0B4}", wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += 1;
                } else {
                    // Crisp soft-padded rounded bar fallback (zero Nerd Font PUA).
                    for (idx, seg) in items.iter().enumerate() {
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        if idx == 0 {
                            buf.push_str("  ");
                            width += 2;
                        } else {
                            buf.push(' ');
                            width += 1;
                        }
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        if idx == last_idx {
                            buf.push_str("  ");
                            width += 2;
                        } else {
                            buf.push(' ');
                            width += 1;
                        }
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text);
                    }
                }
            }
            PromptShape::Pill => {
                // Full separated segment pills with a 1-space gap between pills.
                for (idx, seg) in items.iter().enumerate() {
                    if idx > 0 {
                        buf.push(' ');
                        width += 1;
                    }
                    if icons {
                        push_fg(&mut buf, seg.bg, wrap_zsh);
                        push_text(&mut buf, "\u{E0B6}", wrap_zsh);
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        push_fg(&mut buf, seg.bg, wrap_zsh);
                        push_text(&mut buf, "\u{E0B4}", wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    } else {
                        push_fg(&mut buf, seg.bg, wrap_zsh);
                        push_text(&mut buf, "(", wrap_zsh);
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        push_fg(&mut buf, seg.bg, wrap_zsh);
                        push_text(&mut buf, ")", wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 4;
                    }
                }
            }
            PromptShape::Arrow => {
                let tri_right = if icons { "\u{E0B0}" } else { "▸" };
                let tri_left = if icons { "\u{E0B2}" } else { "◂" };
                if is_right {
                    for (idx, seg) in items.iter().enumerate() {
                        if idx == 0 {
                            push_fg(&mut buf, seg.bg, wrap_zsh);
                            push_text(&mut buf, tri_left, wrap_zsh);
                        } else {
                            let prev = &items[idx - 1];
                            push_bg_fg(&mut buf, prev.bg, seg.bg, wrap_zsh);
                            push_text(&mut buf, tri_left, wrap_zsh);
                        }
                        width += 1;
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    }
                } else {
                    for (idx, seg) in items.iter().enumerate() {
                        if idx > 0 {
                            let prev = &items[idx - 1];
                            push_bg_fg(&mut buf, seg.bg, prev.bg, wrap_zsh);
                            push_text(&mut buf, tri_right, wrap_zsh);
                            width += 1;
                        }
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    }
                    push_fg(&mut buf, items[last_idx].bg, wrap_zsh);
                    push_text(&mut buf, tri_right, wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += 1;
                }
            }
            PromptShape::Slanted => {
                let slash_right = if icons { "\u{E0B8}" } else { "/" };
                let slash_left = if icons { "\u{E0BA}" } else { "/" };
                if is_right {
                    for (idx, seg) in items.iter().enumerate() {
                        if idx == 0 {
                            push_fg(&mut buf, seg.bg, wrap_zsh);
                            push_text(&mut buf, slash_left, wrap_zsh);
                        } else {
                            let prev = &items[idx - 1];
                            push_bg_fg(&mut buf, prev.bg, seg.bg, wrap_zsh);
                            push_text(&mut buf, slash_left, wrap_zsh);
                        }
                        width += 1;
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    }
                } else {
                    for (idx, seg) in items.iter().enumerate() {
                        if idx > 0 {
                            let prev = &items[idx - 1];
                            push_bg_fg(&mut buf, seg.bg, prev.bg, wrap_zsh);
                            push_text(&mut buf, slash_right, wrap_zsh);
                            width += 1;
                        }
                        push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                        if seg.bold {
                            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                        }
                        buf.push(' ');
                        push_text(&mut buf, &seg.text, wrap_zsh);
                        buf.push(' ');
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&seg.text) + 2;
                    }
                    push_fg(&mut buf, items[last_idx].bg, wrap_zsh);
                    push_text(&mut buf, slash_right, wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += 1;
                }
            }
            PromptShape::Fade => {
                // Shaded block fade caps (works in every font, zero Nerd Font required).
                push_fg(&mut buf, items[0].bg, wrap_zsh);
                push_text(&mut buf, "░▒▓", wrap_zsh);
                width += 3;
                for seg in items {
                    push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
                    if seg.bold {
                        push_esc(&mut buf, "\x1b[1m", wrap_zsh);
                    }
                    buf.push(' ');
                    push_text(&mut buf, &seg.text, wrap_zsh);
                    buf.push(' ');
                    push_reset(&mut buf, wrap_zsh);
                    width += display_width(&seg.text) + 2;
                }
                push_fg(&mut buf, items[last_idx].bg, wrap_zsh);
                push_text(&mut buf, "▓▒░", wrap_zsh);
                push_reset(&mut buf, wrap_zsh);
                width += 3;
            }
        }
        return (buf, width);
    }

    for (idx, seg) in items.iter().enumerate() {
        if idx > 0 {
            match prompt.separators {
                PromptSeparator::Space => {
                    buf.push(' ');
                    width += 1;
                }
                PromptSeparator::Dot => {
                    push_fg(&mut buf, pal.muted, wrap_zsh);
                    push_text(&mut buf, " · ", wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += 3;
                }
                PromptSeparator::Bar => {
                    push_fg(&mut buf, pal.muted, wrap_zsh);
                    push_text(&mut buf, " │ ", wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += 3;
                }
                PromptSeparator::Words => {
                    let word = word_separator_for(seg.kind, is_right);
                    let sep = format!(" {word} ");
                    push_fg(&mut buf, pal.muted, wrap_zsh);
                    push_text(&mut buf, &sep, wrap_zsh);
                    push_reset(&mut buf, wrap_zsh);
                    width += display_width(&sep);
                }
            }
        }

        push_fg(&mut buf, seg.text_fg, wrap_zsh);
        if seg.bold {
            push_esc(&mut buf, "\x1b[1m", wrap_zsh);
        }
        push_text(&mut buf, &seg.text, wrap_zsh);
        push_reset(&mut buf, wrap_zsh);
        width += display_width(&seg.text);
    }

    (buf, width)
}

fn segment_group_width(
    items: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    is_right: bool,
) -> usize {
    if items.is_empty() {
        return 0;
    }
    if prompt.fill == PromptFill::Blocks {
        let n = items.len();
        let text_sum: usize = items.iter().map(|s| display_width(&s.text)).sum();
        return match prompt.shape {
            PromptShape::Square => text_sum + n * 2,
            PromptShape::Chips => text_sum + n * 2 + (n - 1),
            PromptShape::Rounded => {
                if prompt.icons {
                    text_sum + n * 2 + (n + 1)
                } else {
                    text_sum + n * 2 + 2
                }
            }
            PromptShape::Pill => {
                if prompt.icons {
                    text_sum + n * 2 + (n - 1)
                } else {
                    text_sum + n * 4 + (n - 1)
                }
            }
            PromptShape::Arrow | PromptShape::Slanted => text_sum + n * 2 + n,
            PromptShape::Fade => text_sum + n * 2 + 6,
        };
    }

    let mut width = 0;
    for (idx, seg) in items.iter().enumerate() {
        if idx > 0 {
            width += match prompt.separators {
                PromptSeparator::Space => 1,
                PromptSeparator::Dot | PromptSeparator::Bar => 3,
                PromptSeparator::Words => display_width(word_separator_for(seg.kind, is_right)) + 2,
            };
        }
        width += display_width(&seg.text);
    }
    width
}

fn truncate_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let target = max_width - 1;
    for ch in text.chars() {
        let w = char_display_width(ch);
        if used + w > target {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn shorten_directory_text(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    // Prefer preserving the leaf directory name (`…/<leaf>`) before middle/tail truncation.
    if let Some((_, leaf)) = text.rsplit_once('/')
        && !leaf.is_empty()
    {
        let candidate = format!("…/{leaf}");
        if display_width(&candidate) <= max_width {
            return candidate;
        }
        return truncate_display_width(&candidate, max_width);
    }
    truncate_display_width(text, max_width)
}

fn total_line_width(
    left: &[RenderedSegment],
    right: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    frame_overhead: usize,
    has_top_right: bool,
) -> usize {
    let lw = segment_group_width(left, prompt, false);
    let rw = segment_group_width(right, prompt, true);
    let min_gap = if !left.is_empty() && (!right.is_empty() || has_top_right) {
        1
    } else {
        0
    };
    lw + rw + min_gap + frame_overhead
}

/// Ensures line 1 of the rendered ANSI prompt NEVER exceeds `cols` columns (preventing
/// broken multi-line badge wraps when zoomed in or inside narrow split panes).
fn fit_prompt_segments_to_width(
    left: &mut Vec<RenderedSegment>,
    right: &mut Vec<RenderedSegment>,
    prompt: &TerminalPromptSettings,
    cols: usize,
    frame_overhead: usize,
    has_top_right: bool,
) {
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 1. Shorten the Directory segment first (down to a readable 18-col floor).
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(dir_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Directory)
    {
        let cur_w = display_width(&dir_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(18);
        if target_w < cur_w {
            dir_seg.text = shorten_directory_text(&dir_seg.text, target_w);
        }
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 2. Progressively drop lowest-priority right segments (keeping ExitStatus last).
    const RIGHT_DROP_ORDER: &[PromptSegment] = &[
        PromptSegment::Shell,
        PromptSegment::Host,
        PromptSegment::Context,
        PromptSegment::NodeVersion,
        PromptSegment::RustVersion,
        PromptSegment::PythonVenv,
        PromptSegment::Clock,
        PromptSegment::CommandDuration,
        PromptSegment::ExitStatus,
    ];
    for &kind in RIGHT_DROP_ORDER {
        if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
            return;
        }
        if let Some(pos) = right.iter().rposition(|s| s.kind == kind) {
            right.remove(pos);
        }
    }
    while !right.is_empty()
        && total_line_width(left, right, prompt, frame_overhead, has_top_right) > cols
    {
        right.pop();
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 3. Tighten Directory further down to 10 cols, then truncate Git branch down to 8 cols.
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(dir_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Directory)
    {
        let cur_w = display_width(&dir_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(10);
        if target_w < cur_w {
            dir_seg.text = shorten_directory_text(&dir_seg.text, target_w);
        }
    }
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(git_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Git)
    {
        let cur_w = display_width(&git_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(8);
        git_seg.text = truncate_display_width(&git_seg.text, target_w);
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 4. Drop non-directory left segments if still overflowing an ultra-narrow split.
    while left.len() > 1
        && total_line_width(left, right, prompt, frame_overhead, has_top_right) > cols
    {
        if let Some(pos) = left.iter().rposition(|s| s.kind != PromptSegment::Directory) {
            left.remove(pos);
        } else {
            break;
        }
    }

    // 5. Final hard clamp on the remaining segment so line 1 strictly fits within `cols`.
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(seg) = left.first_mut()
    {
        let cur_w = display_width(&seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(1);
        seg.text = truncate_display_width(&seg.text, target_w);
    }
}

fn build_segment(
    seg: PromptSegment,
    prompt: &TerminalPromptSettings,
    ctx: &PromptRenderContext,
    pal: &AnsiPalette,
) -> Option<RenderedSegment> {
    let show_icon = prompt.icons;

    match seg {
        PromptSegment::OsIcon => {
            let text = if show_icon {
                if cfg!(target_os = "macos") {
                    "\u{f8ff}".to_string()
                } else {
                    "●".to_string()
                }
            } else if cfg!(target_os = "macos") {
                "mac".to_string()
            } else if cfg!(target_os = "linux") {
                "linux".to_string()
            } else {
                "os".to_string()
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.dir_bg,
                fg: pal.dir_fg,
                text_fg: pal.os_text,
                bold: false,
            })
        }
        PromptSegment::Directory => {
            let text = format_prompt_directory(
                &ctx.cwd,
                ctx.repo_root.as_deref(),
                ctx.home_dir.as_deref(),
                prompt.directory_style,
            );
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.dir_bg,
                fg: pal.dir_fg,
                text_fg: pal.dir_text,
                bold: true,
            })
        }
        PromptSegment::Git => {
            let branch = ctx.git_branch.as_deref()?;
            let text = format_prompt_git(
                branch,
                ctx.git_ahead,
                ctx.git_modified,
                ctx.git_untracked,
                prompt.git_style,
            );
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.git_bg,
                fg: pal.git_fg,
                text_fg: pal.git_text,
                bold: false,
            })
        }
        PromptSegment::CommandDuration => {
            if ctx.duration_ms == 0 {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: format_duration_compact(ctx.duration_ms),
                bg: pal.dur_bg,
                fg: pal.dur_fg,
                text_fg: pal.dur_text,
                bold: false,
            })
        }
        PromptSegment::NodeVersion => {
            let ver = ctx.node_version.as_deref()?;
            let text = format!("node {}", ver.trim_start_matches('v'));
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::RustVersion => {
            let ver = ctx.rust_version.as_deref()?;
            let text = if ver == "rust" {
                "rust".to_string()
            } else {
                format!("rs {ver}")
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::PythonVenv => {
            let venv = ctx.python_venv.as_deref()?;
            Some(RenderedSegment {
                kind: seg,
                text: format!("({venv})"),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Context => {
            let text = if let Some(profile) = ctx.aws_profile.as_deref() {
                if let Some(region) = ctx.aws_region.as_deref() {
                    format!("aws {profile} ({region})")
                } else {
                    format!("aws {profile}")
                }
            } else if let Some(gc) = ctx.gcloud_context.as_deref() {
                format!("gcp {gc}")
            } else if !ctx.user.is_empty() && !ctx.host.is_empty() {
                format!("{}@{}", ctx.user, ctx.host)
            } else {
                return None;
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: if ctx.aws_profile.is_some() || ctx.gcloud_context.is_some() {
                    pal.dur_text
                } else {
                    pal.meta_text
                },
                bold: false,
            })
        }
        PromptSegment::ExitStatus => {
            if ctx.exit_code == 0 {
                return None;
            }
            let text = if show_icon {
                format!("✗ {}", ctx.exit_code)
            } else {
                format!("× {}", ctx.exit_code)
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.error,
                fg: Rgb(0xFF, 0xFF, 0xFF),
                text_fg: pal.error,
                bold: true,
            })
        }
        PromptSegment::Clock => {
            let (h, m, s) = ctx.clock_hms;
            Some(RenderedSegment {
                kind: seg,
                text: format_clock_hms(h, m, s, prompt.clock_style),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Host => {
            if ctx.host.is_empty() {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: ctx.host.clone(),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Shell => {
            if ctx.shell.is_empty() {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: ctx.shell.clone(),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
    }
}

fn word_separator_for(seg: PromptSegment, is_right: bool) -> &'static str {
    match seg {
        PromptSegment::Git => "on",
        PromptSegment::NodeVersion | PromptSegment::RustVersion | PromptSegment::PythonVenv => {
            "via"
        }
        PromptSegment::Clock => "at",
        PromptSegment::Directory => "in",
        PromptSegment::CommandDuration => "took",
        _ if is_right => "at",
        _ => "on",
    }
}

pub(crate) fn sanitize_prompt_glyph(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '\'' && *c != '\\' && *c != '`')
        .filter(|c| !is_nerd_font_pua(*c))
        .take(4)
        .collect();
    if cleaned.is_empty() {
        "❯".to_string()
    } else {
        cleaned
    }
}

fn is_nerd_font_pua(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FE)
}

fn push_esc(out: &mut String, seq: &str, wrap_zsh: bool) {
    if wrap_zsh {
        out.push_str("%{");
        out.push_str(seq);
        out.push_str("%}");
    } else {
        out.push_str(seq);
    }
}

fn push_fg(out: &mut String, rgb: Rgb, wrap_zsh: bool) {
    let seq = format!("\x1b[38;2;{};{};{}m", rgb.0, rgb.1, rgb.2);
    push_esc(out, &seq, wrap_zsh);
}

fn push_bg_fg(out: &mut String, bg: Rgb, fg: Rgb, wrap_zsh: bool) {
    let seq = format!(
        "\x1b[48;2;{};{};{}m\x1b[38;2;{};{};{}m",
        bg.0, bg.1, bg.2, fg.0, fg.1, fg.2
    );
    push_esc(out, &seq, wrap_zsh);
}

fn push_reset(out: &mut String, wrap_zsh: bool) {
    push_esc(out, "\x1b[0m", wrap_zsh);
}

fn push_text(out: &mut String, text: &str, wrap_zsh: bool) {
    if wrap_zsh && text.contains('%') {
        for ch in text.chars() {
            if ch == '%' {
                out.push_str("%%");
            } else {
                out.push(ch);
            }
        }
    } else {
        out.push_str(text);
    }
}

fn char_display_width(c: char) -> usize {
    if c.is_control() {
        return 0;
    }
    let cp = c as u32;
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200D
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

pub fn format_prompt_directory(
    cwd: &Path,
    repo_root: Option<&Path>,
    home_dir: Option<&Path>,
    style: PromptDirectoryStyle,
) -> String {
    let full_path = format_full_path(cwd, home_dir);

    match style {
        PromptDirectoryStyle::FullPath => full_path,
        PromptDirectoryStyle::FromRepo => {
            if let Some(root) = repo_root
                && let Ok(rel) = cwd.strip_prefix(root)
                && let Some(repo_name) = root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
            {
                if rel.as_os_str().is_empty() {
                    return repo_name.to_string();
                }
                return format!("{repo_name}/{}", rel.display());
            }
            full_path
        }
        PromptDirectoryStyle::LastThree => {
            if full_path == "/" || full_path == "~" {
                return full_path;
            }
            let segments: Vec<&str> = full_path
                .split('/')
                .filter(|seg| !seg.is_empty())
                .collect();
            if segments.len() <= 3 {
                full_path
            } else {
                let tail = &segments[segments.len() - 3..];
                format!("…/{}", tail.join("/"))
            }
        }
        PromptDirectoryStyle::LastOnly => {
            if let Some(home) = home_dir
                && cwd == home
            {
                return "~".to_string();
            }
            cwd.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| "/".to_string())
        }
    }
}

fn format_full_path(cwd: &Path, home_dir: Option<&Path>) -> String {
    if let Some(home) = home_dir
        && let Ok(rel) = cwd.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    let display = cwd.display().to_string();
    if display.is_empty() {
        "/".to_string()
    } else {
        display
    }
}

pub fn format_prompt_git(
    branch: &str,
    ahead: usize,
    modified: usize,
    untracked: usize,
    style: PromptGitStyle,
) -> String {
    let dirty = ahead > 0 || modified > 0 || untracked > 0;
    match style {
        PromptGitStyle::Counts => {
            let mut out = branch.to_string();
            if ahead > 0 {
                out.push_str(&format!(" ↑{ahead}"));
            }
            if modified > 0 {
                out.push_str(&format!(" !{modified}"));
            }
            if untracked > 0 {
                out.push_str(&format!(" ?{untracked}"));
            }
            out
        }
        PromptGitStyle::Symbols => {
            let mut syms = String::new();
            if modified > 0 {
                syms.push('!');
            }
            if ahead > 0 {
                syms.push('↑');
            }
            if untracked > 0 {
                syms.push('?');
            }
            if syms.is_empty() {
                branch.to_string()
            } else {
                format!("{branch} [{syms}]")
            }
        }
        PromptGitStyle::Compact => {
            if dirty {
                format!("{branch} *")
            } else {
                branch.to_string()
            }
        }
        PromptGitStyle::BranchOnly => branch.to_string(),
        PromptGitStyle::GitParen => {
            if dirty {
                format!("git:({branch})*")
            } else {
                format!("git:({branch})")
            }
        }
    }
}

pub fn format_clock_hms(hour: u32, minute: u32, second: u32, style: PromptClockStyle) -> String {
    let h = hour % 24;
    let m = minute % 60;
    let s = second % 60;
    match style {
        PromptClockStyle::Hour24 => format!("{h:02}:{m:02}"),
        PromptClockStyle::Hour24WithSeconds => format!("{h:02}:{m:02}:{s:02}"),
        PromptClockStyle::Hour12 => {
            let (h12, meridiem) = match h {
                0 => (12, "AM"),
                1..=11 => (h, "AM"),
                12 => (12, "PM"),
                _ => (h - 12, "PM"),
            };
            format!("{h12}:{m:02} {meridiem}")
        }
    }
}

pub fn format_duration_compact(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else if ms < 3_600_000 {
        let total_s = ms / 1_000;
        let mins = total_s / 60;
        let secs = total_s % 60;
        format!("{mins}m{secs:02}s")
    } else {
        let total_s = ms / 1_000;
        let hours = total_s / 3_600;
        let mins = (total_s % 3_600) / 60;
        format!("{hours}h{mins:02}m")
    }
}

pub fn parse_git_porcelain_summary(stdout: &str) -> (Option<String>, usize, usize, usize) {
    let mut branch: Option<String> = None;
    let mut ahead: usize = 0;
    let mut modified: usize = 0;
    let mut untracked: usize = 0;

    for line in stdout.lines() {
        if let Some(branch_line) = line.strip_prefix("## ") {
            let (branch_part, tracking_part) = branch_line
                .split_once("...")
                .map(|(b, t)| (b, Some(t)))
                .unwrap_or((branch_line, None));
            let trimmed = branch_part.trim();
            let cleaned = trimmed
                .strip_prefix("No commits yet on ")
                .or_else(|| trimmed.strip_prefix("Initial commit on "))
                .unwrap_or(trimmed);
            if !cleaned.is_empty() && !cleaned.starts_with("HEAD (") {
                branch = Some(cleaned.to_string());
            }
            if let Some(tracking) = tracking_part
                && let Some(open) = tracking.find('[')
                && let Some(after) = tracking.get(open + 1..)
                && let Some(close) = after.find(']')
                && let Some(inner) = after.get(..close)
            {
                for part in inner.split(',') {
                    if let Some(n) = part.trim().strip_prefix("ahead ") {
                        ahead = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }

        let bytes = line.as_bytes();
        if bytes.len() < 2 {
            continue;
        }
        if bytes[0] == b'?' && bytes[1] == b'?' {
            untracked += 1;
        } else if bytes[0] != b' ' || bytes[1] != b' ' {
            modified += 1;
        }
    }

    (branch, ahead, modified, untracked)
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn normalize_shell_name(shell_hint: &str) -> String {
    let trimmed = shell_hint.trim();
    if !trimmed.is_empty()
        && let Some(base) = Path::new(trimmed).file_name().and_then(|s| s.to_str())
        && !base.is_empty()
    {
        return base.to_string();
    }
    std::env::var("SHELL")
        .ok()
        .and_then(|s| {
            Path::new(&s)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "zsh".to_string())
}

fn detect_python_venv() -> Option<String> {
    if let Some(venv_path) = env_non_empty("VIRTUAL_ENV") {
        let name = Path::new(&venv_path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("venv");
        return Some(name.to_string());
    }
    env_non_empty("CONDA_DEFAULT_ENV")
}

fn read_node_marker(dir: &Path) -> Option<String> {
    for name in [".nvmrc", ".node-version"] {
        let candidate = dir.join(name);
        if let Ok(content) = std::fs::read_to_string(&candidate)
            && let Some(line) = content.lines().map(str::trim).find(|l| !l.is_empty())
        {
            return Some(if line.starts_with('v') {
                line.to_string()
            } else {
                format!("v{line}")
            });
        }
    }
    None
}

fn detect_node_version_fast(cwd: &Path, repo_root: Option<&Path>) -> Option<String> {
    if let Some(ver) = read_node_marker(cwd).or_else(|| repo_root.and_then(read_node_marker)) {
        return Some(ver);
    }
    let has_pkg = cwd.join("package.json").is_file()
        || repo_root.is_some_and(|r| r != cwd && r.join("package.json").is_file());
    if has_pkg
        && let Some(nvm_bin) = env_non_empty("NVM_BIN")
        && let Some(ver) = Path::new(&nvm_bin)
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
    {
        return Some(ver.to_string());
    }
    None
}

fn read_rust_toolchain_channel(dir: &Path) -> Option<String> {
    let toml_path = dir.join("rust-toolchain.toml");
    if let Ok(content) = std::fs::read_to_string(&toml_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("channel")
                && let Some((_, val)) = rest.split_once('=')
            {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    let plain_path = dir.join("rust-toolchain");
    if let Ok(content) = std::fs::read_to_string(&plain_path)
        && let Some(line) = content.lines().map(str::trim).find(|l| !l.is_empty())
    {
        return Some(line.to_string());
    }
    None
}

fn detect_rust_version_fast(cwd: &Path, repo_root: Option<&Path>) -> Option<String> {
    if let Some(ch) = read_rust_toolchain_channel(cwd)
        .or_else(|| repo_root.and_then(read_rust_toolchain_channel))
    {
        return Some(ch);
    }
    let has_cargo = cwd.join("Cargo.toml").is_file()
        || repo_root.is_some_and(|r| r != cwd && r.join("Cargo.toml").is_file());
    if has_cargo {
        return env_non_empty("RUSTUP_TOOLCHAIN").or_else(|| Some("rust".to_string()));
    }
    None
}

fn resolve_short_hostname() -> String {
    for key in ["HOST", "HOSTNAME"] {
        if let Some(raw) = env_non_empty(key) {
            let short = raw.split('.').next().unwrap_or("").trim();
            if !short.is_empty() {
                return short.to_string();
            }
        }
    }
    #[cfg(unix)]
    {
        if let Some(host) = posix_short_hostname() {
            return host;
        }
    }
    "local".to_string()
}

#[cfg(unix)]
fn posix_short_hostname() -> Option<String> {
    unsafe extern "C" {
        fn gethostname(name: *mut std::ffi::c_char, len: usize) -> std::ffi::c_int;
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { gethostname(buf.as_mut_ptr().cast::<std::ffi::c_char>(), buf.len() - 1) };
    if rc != 0 {
        return None;
    }
    let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let raw = std::str::from_utf8(&buf[..nul_pos]).ok()?;
    let short = raw.split('.').next().unwrap_or("").trim();
    if short.is_empty() {
        None
    } else {
        Some(short.to_string())
    }
}

#[cfg(unix)]
fn current_local_hms() -> (u32, u32, u32) {
    #[repr(C)]
    struct PosixTm {
        tm_sec: std::ffi::c_int,
        tm_min: std::ffi::c_int,
        tm_hour: std::ffi::c_int,
        tm_mday: std::ffi::c_int,
        tm_mon: std::ffi::c_int,
        tm_year: std::ffi::c_int,
        tm_wday: std::ffi::c_int,
        tm_yday: std::ffi::c_int,
        tm_isdst: std::ffi::c_int,
        tm_gmtoff: std::ffi::c_long,
        tm_zone: *const std::ffi::c_char,
        _pad: [u64; 4],
    }

    unsafe extern "C" {
        fn localtime_r(timep: *const std::ffi::c_long, result: *mut PosixTm) -> *mut PosixTm;
    }

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as std::ffi::c_long)
        .unwrap_or(0);
    let mut out = PosixTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
        _pad: [0; 4],
    };
    let res = unsafe { localtime_r(&secs, &mut out) };
    if res.is_null() {
        return utc_hms_fallback();
    }
    (
        out.tm_hour.clamp(0, 23) as u32,
        out.tm_min.clamp(0, 59) as u32,
        out.tm_sec.clamp(0, 59) as u32,
    )
}

#[cfg(not(unix))]
fn current_local_hms() -> (u32, u32, u32) {
    utc_hms_fallback()
}

fn utc_hms_fallback() -> (u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86_400;
    let h = (day_secs / 3600) as u32;
    let m = ((day_secs % 3600) / 60) as u32;
    let s = (day_secs % 60) as u32;
    (h, m, s)
}

// ── Zero-Fork Pure-Zsh Native Prompt Compiler ─────────────────────────────────

fn zsh_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn zsh_fg_ansi_literal(rgb: Rgb) -> String {
    format!("$'%{{{}%}}'", format!("\\033[38;2;{};{};{}m", rgb.0, rgb.1, rgb.2))
}

fn zsh_bg_ansi_literal(rgb: Rgb) -> String {
    format!("$'%{{{}%}}'", format!("\\033[48;2;{};{};{}m", rgb.0, rgb.1, rgb.2))
}

fn zsh_bg_fg_ansi_literal(bg: Rgb, fg: Rgb) -> String {
    format!(
        "$'%{{{}%}}'",
        format!(
            "\\033[48;2;{};{};{}m\\033[38;2;{};{};{}m",
            bg.0, bg.1, bg.2, fg.0, fg.1, fg.2
        )
    )
}

fn zsh_segment_style_vars(
    seg: PromptSegment,
    is_blocks: bool,
) -> (&'static str, &'static str, &'static str, bool) {
    let (style_var, bg_fg_var, bg_raw_var) = match (seg, is_blocks) {
        (PromptSegment::OsIcon, true) => ("$_TE_B_DIR", "$_TE_BFG_DIR", "$_TE_BG_DIR"),
        (PromptSegment::OsIcon, false) => ("$_TE_T_OS", "$_TE_BFG_DIR", "$_TE_BG_DIR"),
        (PromptSegment::Directory, true) => ("$_TE_B_DIR", "$_TE_BFG_DIR", "$_TE_BG_DIR"),
        (PromptSegment::Directory, false) => ("$_TE_T_DIR", "$_TE_BFG_DIR", "$_TE_BG_DIR"),
        (PromptSegment::Git, true) => ("$_TE_B_GIT", "$_TE_BFG_GIT", "$_TE_BG_GIT"),
        (PromptSegment::Git, false) => ("$_TE_T_GIT", "$_TE_BFG_GIT", "$_TE_BG_GIT"),
        (PromptSegment::CommandDuration, true) => ("$_TE_B_DUR", "$_TE_BFG_DUR", "$_TE_BG_DUR"),
        (PromptSegment::CommandDuration, false) => ("$_TE_T_DUR", "$_TE_BFG_DUR", "$_TE_BG_DUR"),
        (PromptSegment::ExitStatus, true) => ("$_TE_B_ERR", "$_TE_BFG_ERR", "$_TE_BG_ERR"),
        (PromptSegment::ExitStatus, false) => ("$_TE_T_ERR", "$_TE_BFG_ERR", "$_TE_BG_ERR"),
        (_, true) => ("$_TE_B_META", "$_TE_BFG_META", "$_TE_BG_META"),
        (_, false) => ("$_TE_T_META", "$_TE_BFG_META", "$_TE_BG_META"),
    };
    let bold = matches!(seg, PromptSegment::Directory | PromptSegment::ExitStatus);
    (style_var, bg_fg_var, bg_raw_var, bold)
}

fn emit_zsh_segment_collector(
    out: &mut String,
    seg: PromptSegment,
    prompt: &TerminalPromptSettings,
    side_prefix: &str,
    is_right: bool,
) {
    let is_blocks = prompt.fill == PromptFill::Blocks;
    let (style_var, bg_fg_var, bg_raw_var, bold) = zsh_segment_style_vars(seg, is_blocks);
    let bold_str = if bold { "${_TE_BOLD}" } else { "" };
    let word_sep = word_separator_for(seg, is_right);

    out.push_str("  _te_seg_txt=\"\"\n");
    out.push_str(&format!("  _te_seg_style=\"{style_var}{bold_str}\"\n"));
    if is_blocks {
        out.push_str(&format!("  _te_seg_bfg=\"{bg_fg_var}\"\n"));
        out.push_str(&format!("  _te_seg_bg=\"{bg_raw_var}\"\n"));
    }

    match seg {
        PromptSegment::OsIcon => {
            let icon = if prompt.icons {
                if cfg!(target_os = "macos") {
                    "\u{f8ff}"
                } else {
                    "●"
                }
            } else if cfg!(target_os = "macos") {
                "mac"
            } else if cfg!(target_os = "linux") {
                "linux"
            } else {
                "os"
            };
            out.push_str(&format!("  _te_seg_txt={}\n", zsh_single_quote(icon)));
        }
        PromptSegment::Directory => {
            out.push_str("  _te_seg_txt=\"$_te_dir_txt\"\n");
        }
        PromptSegment::Git => {
            out.push_str("  _te_seg_txt=\"$_te_git_txt\"\n");
        }
        PromptSegment::CommandDuration => {
            out.push_str("  if (( _dur_ms > 0 )); then\n");
            out.push_str("    if (( _dur_ms < 1000 )); then\n");
            out.push_str("      _te_seg_txt=\"${_dur_ms}ms\"\n");
            out.push_str("    elif (( _dur_ms < 60000 )); then\n");
            out.push_str("      local _tenths=$(( (_dur_ms + 50) / 100 ))\n");
            out.push_str("      _te_seg_txt=\"$(( _tenths / 10 )).$(( _tenths % 10 ))s\"\n");
            out.push_str("    elif (( _dur_ms < 3600000 )); then\n");
            out.push_str("      local _ts=$(( _dur_ms / 1000 ))\n");
            out.push_str("      builtin printf -v _te_seg_txt '%dm%02ds' $(( _ts / 60 )) $(( _ts % 60 ))\n");
            out.push_str("    else\n");
            out.push_str("      local _ts=$(( _dur_ms / 1000 ))\n");
            out.push_str("      builtin printf -v _te_seg_txt '%dh%02dm' $(( _ts / 3600 )) $(( (_ts % 3600) / 60 ))\n");
            out.push_str("    fi\n");
            out.push_str("  fi\n");
        }
        PromptSegment::ExitStatus => {
            let sym = if prompt.icons { "✗" } else { "×" };
            out.push_str("  if (( _ec != 0 )); then\n");
            out.push_str(&format!("    _te_seg_txt=\"{sym} $_ec\"\n"));
            out.push_str("  fi\n");
        }
        PromptSegment::Clock => {
            out.push_str("  if (( $+builtins[strftime] )) || (( $+functions[strftime] )); then\n");
            match prompt.clock_style {
                PromptClockStyle::Hour24 => {
                    out.push_str("    strftime -s _te_seg_txt '%H:%M' \"${EPOCHSECONDS:-0}\"\n");
                }
                PromptClockStyle::Hour24WithSeconds => {
                    out.push_str("    strftime -s _te_seg_txt '%H:%M:%S' \"${EPOCHSECONDS:-0}\"\n");
                }
                PromptClockStyle::Hour12 => {
                    out.push_str("    strftime -s _te_seg_txt '%l:%M %p' \"${EPOCHSECONDS:-0}\"\n");
                    out.push_str("    _te_seg_txt=\"${_te_seg_txt# }\"\n");
                }
            }
            out.push_str("  fi\n");
        }
        PromptSegment::Context => {
            out.push_str("  local _aws_p=\"${AWS_PROFILE:-${AWS_DEFAULT_PROFILE:-}}\"\n");
            out.push_str("  local _aws_r=\"${AWS_REGION:-${AWS_DEFAULT_REGION:-}}\"\n");
            out.push_str("  local _gcp=\"${CLOUDSDK_CORE_PROJECT:-${GOOGLE_CLOUD_PROJECT:-}}\"\n");
            out.push_str("  if [[ -n \"$_aws_p\" ]]; then\n");
            out.push_str("    if [[ -n \"$_aws_r\" ]]; then\n");
            out.push_str("      _te_seg_txt=\"aws ${_aws_p} (${_aws_r})\"\n");
            out.push_str("    else\n");
            out.push_str("      _te_seg_txt=\"aws ${_aws_p}\"\n");
            out.push_str("    fi\n");
            if !is_blocks {
                out.push_str("    _te_seg_style=\"$_TE_T_DUR\"\n");
            }
            out.push_str("  elif [[ -n \"$_gcp\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"gcp ${_gcp}\"\n");
            if !is_blocks {
                out.push_str("    _te_seg_style=\"$_TE_T_DUR\"\n");
            }
            out.push_str("  elif [[ -n \"${USER:-}\" && -n \"${HOST:-}\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"${USER}@${HOST%%.*}\"\n");
            out.push_str("  fi\n");
        }
        PromptSegment::PythonVenv => {
            out.push_str("  if [[ -n \"${VIRTUAL_ENV:-}\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"(${VIRTUAL_ENV:t})\"\n");
            out.push_str("  elif [[ -n \"${CONDA_DEFAULT_ENV:-}\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"(${CONDA_DEFAULT_ENV})\"\n");
            out.push_str("  fi\n");
        }
        PromptSegment::NodeVersion => {
            out.push_str("  local _nv=\"\" _nf=\"\"\n");
            out.push_str("  for _nf in \"$PWD/.nvmrc\" \"$PWD/.node-version\" \"${_te_repo_root:+$_te_repo_root/.nvmrc}\" \"${_te_repo_root:+$_te_repo_root/.node-version}\"; do\n");
            out.push_str("    if [[ -n \"$_nf\" && -r \"$_nf\" ]]; then\n");
            out.push_str("      IFS= read -r _nv < \"$_nf\" 2>/dev/null\n");
            out.push_str("      _nv=\"${_nv##[[:space:]]##}\"\n");
            out.push_str("      _nv=\"${_nv%%[[:space:]]##}\"\n");
            out.push_str("      [[ -n \"$_nv\" ]] && break\n");
            out.push_str("    fi\n");
            out.push_str("  done\n");
            out.push_str("  if [[ -z \"$_nv\" && -n \"${NVM_BIN:-}\" ]] && [[ -f \"$PWD/package.json\" || ( -n \"$_te_repo_root\" && -f \"$_te_repo_root/package.json\" ) ]]; then\n");
            out.push_str("    _nv=\"${NVM_BIN:h:t}\"\n");
            out.push_str("  fi\n");
            out.push_str("  if [[ -n \"$_nv\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"node ${_nv#v}\"\n");
            out.push_str("  fi\n");
        }
        PromptSegment::RustVersion => {
            out.push_str("  local _rv=\"\" _rf=\"\" _rl=\"\"\n");
            out.push_str("  for _rf in \"$PWD/rust-toolchain.toml\" \"${_te_repo_root:+$_te_repo_root/rust-toolchain.toml}\"; do\n");
            out.push_str("    if [[ -n \"$_rf\" && -r \"$_rf\" ]]; then\n");
            out.push_str("      while IFS= read -r _rl; do\n");
            out.push_str("        if [[ \"$_rl\" == *channel*=* ]]; then\n");
            out.push_str("          _rv=\"${_rl#*=}\"\n");
            out.push_str("          _rv=\"${_rv//[\\\"\\\'[:space:]]/}\"\n");
            out.push_str("          [[ -n \"$_rv\" ]] && break\n");
            out.push_str("        fi\n");
            out.push_str("      done < \"$_rf\"\n");
            out.push_str("      [[ -n \"$_rv\" ]] && break\n");
            out.push_str("    fi\n");
            out.push_str("  done\n");
            out.push_str("  if [[ -z \"$_rv\" ]]; then\n");
            out.push_str("    for _rf in \"$PWD/rust-toolchain\" \"${_te_repo_root:+$_te_repo_root/rust-toolchain}\"; do\n");
            out.push_str("      if [[ -n \"$_rf\" && -r \"$_rf\" ]]; then\n");
            out.push_str("        IFS= read -r _rv < \"$_rf\" 2>/dev/null\n");
            out.push_str("        _rv=\"${_rv//[[:space:]]/}\"\n");
            out.push_str("        [[ -n \"$_rv\" ]] && break\n");
            out.push_str("      fi\n");
            out.push_str("    done\n");
            out.push_str("  fi\n");
            out.push_str("  if [[ -z \"$_rv\" ]] && [[ -f \"$PWD/Cargo.toml\" || ( -n \"$_te_repo_root\" && -f \"$_te_repo_root/Cargo.toml\" ) ]]; then\n");
            out.push_str("    _rv=\"${RUSTUP_TOOLCHAIN:-rust}\"\n");
            out.push_str("  fi\n");
            out.push_str("  if [[ -n \"$_rv\" ]]; then\n");
            out.push_str("    if [[ \"$_rv\" == 'rust' ]]; then\n");
            out.push_str("      _te_seg_txt='rust'\n");
            out.push_str("    else\n");
            out.push_str("      _te_seg_txt=\"rs ${_rv}\"\n");
            out.push_str("    fi\n");
            out.push_str("  fi\n");
        }
        PromptSegment::Host => {
            out.push_str("  if [[ -n \"${HOST:-}\" ]]; then\n");
            out.push_str("    _te_seg_txt=\"${HOST%%.*}\"\n");
            out.push_str("  fi\n");
        }
        PromptSegment::Shell => {
            out.push_str("  _te_seg_txt='zsh'\n");
        }
    }

    let kind_name = format!("{seg:?}");
    out.push_str("  if [[ -n \"$_te_seg_txt\" ]]; then\n");
    out.push_str(&format!("    {side_prefix}_kinds+=('{kind_name}')\n"));
    out.push_str(&format!("    {side_prefix}_txts+=(\"$_te_seg_txt\")\n"));
    out.push_str(&format!("    {side_prefix}_styles+=(\"$_te_seg_style\")\n"));
    out.push_str(&format!("    {side_prefix}_words+=('{word_sep}')\n"));
    if is_blocks {
        out.push_str(&format!("    {side_prefix}_bfgs+=(\"$_te_seg_bfg\")\n"));
        out.push_str(&format!("    {side_prefix}_bgs+=(\"$_te_seg_bg\")\n"));
    }
    out.push_str("  fi\n");
}

/// Compiles `TerminalPromptSettings` into a pure zero-fork zsh prompt script.
///
/// The generated script uses ONLY zsh builtins (`zsh/datetime`, `zsh/stat`, `read -r`,
/// `builtin printf`, parameter expansion) on `precmd` and `TRAPWINCH` — zero `$TERM_EMU_BIN`
/// forks on every prompt or terminal resize.
///
/// When `PromptGitStyle` needs dirty counts (`!= BranchOnly`), git dirty status is cached by
/// `(repo_root, .git/index mtime, .git/HEAD mtime)` via `zstat` (zero forks on idle Enter or
/// `TRAPWINCH`) and refreshed asynchronously via `zle -F` after the prompt is painted so
/// `precmd` never blocks.
pub fn generate_zero_fork_zsh_prompt_script(prompt: &TerminalPromptSettings) -> String {
    generate_zero_fork_zsh_prompt_script_with_theme(prompt, None)
}

/// Compiles `TerminalPromptSettings` into a pure zero-fork zsh prompt script using optional
/// live app theme accents for dynamic palette resolution.
pub fn generate_zero_fork_zsh_prompt_script_with_theme(
    prompt: &TerminalPromptSettings,
    theme_accents: Option<PromptThemeAccents>,
) -> String {
    let pal = ansi_palette(prompt.colors, theme_accents);
    let glyph = sanitize_prompt_glyph(&prompt.custom_prompt_glyph);
    let is_blocks = prompt.fill == PromptFill::Blocks;
    let is_p10k_preset = prompt.preset == PromptPreset::P10kConfig;

    let has_seg = |seg: PromptSegment| {
        prompt.left_segments.contains(&seg) || prompt.right_segments.contains(&seg)
    };
    let needs_dir = has_seg(PromptSegment::Directory);
    let needs_git = has_seg(PromptSegment::Git)
        || (needs_dir && prompt.directory_style == PromptDirectoryStyle::FromRepo)
        || has_seg(PromptSegment::NodeVersion)
        || has_seg(PromptSegment::RustVersion);
    let needs_git_dirty = has_seg(PromptSegment::Git) && prompt.git_style != PromptGitStyle::BranchOnly;

    let (top_left, top_right, bottom_left) = match prompt.frame {
        PromptFrame::None => ("", "", ""),
        PromptFrame::Rounded => ("╭─ ", " ─╮", "╰─ "),
        PromptFrame::Square => ("┌─ ", " ─┐", "└─ "),
    };
    let frame_overhead = display_width(top_left) + display_width(top_right);
    let has_top_right = !top_right.is_empty();

    let mut out = String::with_capacity(8192);
    out.push_str("# Generated by TermEmu — zero-fork pure-zsh native prompt\n");
    out.push_str(&format!(
        "# preset={:?} colors={:?} fill={:?} shape={:?} frame={:?} sep={:?} dir={:?} git={:?} clock={:?} icons={}\n",
        prompt.preset,
        prompt.colors,
        prompt.fill,
        prompt.shape,
        prompt.frame,
        prompt.separators,
        prompt.directory_style,
        prompt.git_style,
        prompt.clock_style,
        prompt.icons,
    ));
    out.push_str("zmodload zsh/datetime 2>/dev/null\n");
    out.push_str("zmodload -F zsh/stat b:zstat 2>/dev/null\n\n");

    // Capture the script's absolute path & stat signature at source time for zero-fork live reload.
    out.push_str("typeset -g _TERM_EMU_PROMPT_FILE=\"${${(%):-%x}:A}\"\n");
    out.push_str("typeset -g _TERM_EMU_PROMPT_MTIME=\"\"\n");
    out.push_str("() {\n");
    out.push_str("  local -a _te_st _te_in\n");
    out.push_str("  if [[ -n \"$_TERM_EMU_PROMPT_FILE\" && -r \"$_TERM_EMU_PROMPT_FILE\" ]] && (( $+builtins[zstat] )); then\n");
    out.push_str("    if zstat -A _te_st +mtime \"$_TERM_EMU_PROMPT_FILE\" 2>/dev/null; then\n");
    out.push_str("      zstat -A _te_in +inode \"$_TERM_EMU_PROMPT_FILE\" 2>/dev/null\n");
    out.push_str("      _TERM_EMU_PROMPT_MTIME=\"${_te_st[1]}:${_te_in[1]:-0}\"\n");
    out.push_str("    fi\n");
    out.push_str("  fi\n");
    out.push_str("}\n\n");

    out.push_str("typeset -g _TERM_EMU_ORIG_PROMPT=\"${_TERM_EMU_ORIG_PROMPT:-${PROMPT:-%n@%m %1~ %# }}\"\n");
    out.push_str("typeset -g _TERM_EMU_ORIG_RPROMPT=\"${_TERM_EMU_ORIG_RPROMPT:-${RPROMPT:-}}\"\n");
    out.push_str("typeset -g _TERM_EMU_HAD_CMD=\"${_TERM_EMU_HAD_CMD:-0}\"\n");
    out.push_str("typeset -g _TERM_EMU_LAST_EC=\"${_TERM_EMU_LAST_EC:-0}\"\n");
    out.push_str("typeset -g _TERM_EMU_CMD_START_MS=\"${_TERM_EMU_CMD_START_MS:-0}\"\n");
    out.push_str("typeset -g _TERM_EMU_LAST_DUR_MS=\"${_TERM_EMU_LAST_DUR_MS:-0}\"\n");
    out.push_str("typeset -g _TERM_EMU_LAST_WINCH_MS=\"${_TERM_EMU_LAST_WINCH_MS:-0}\"\n");
    out.push_str(&format!(
        "typeset -g _TERM_EMU_PROMPT_ENABLED={}\n",
        if prompt.enabled { 1 } else { 0 }
    ));
    out.push_str(&format!(
        "typeset -g _TERM_EMU_PROMPT_P10K_DEFER={}\n",
        if is_p10k_preset { 1 } else { 0 }
    ));
    out.push_str(&format!(
        "typeset -g _TERM_EMU_PROMPT_BLANK_LINE={}\n",
        if prompt.blank_line { 1 } else { 0 }
    ));
    out.push_str(&format!(
        "typeset -g _TERM_EMU_PROMPT_GLYPH={}\n",
        zsh_single_quote(&glyph)
    ));

    // Compiled TrueColor palette constants (zero runtime computation)
    out.push_str(&format!("typeset -g _TE_T_DIR={}\n", zsh_fg_ansi_literal(pal.dir_text)));
    out.push_str(&format!("typeset -g _TE_B_DIR={}\n", zsh_bg_fg_ansi_literal(pal.dir_bg, pal.dir_fg)));
    out.push_str(&format!("typeset -g _TE_BG_DIR={}\n", zsh_bg_ansi_literal(pal.dir_bg)));
    out.push_str(&format!("typeset -g _TE_BFG_DIR={}\n", zsh_fg_ansi_literal(pal.dir_bg)));
    out.push_str(&format!("typeset -g _TE_T_GIT={}\n", zsh_fg_ansi_literal(pal.git_text)));
    out.push_str(&format!("typeset -g _TE_B_GIT={}\n", zsh_bg_fg_ansi_literal(pal.git_bg, pal.git_fg)));
    out.push_str(&format!("typeset -g _TE_BG_GIT={}\n", zsh_bg_ansi_literal(pal.git_bg)));
    out.push_str(&format!("typeset -g _TE_BFG_GIT={}\n", zsh_fg_ansi_literal(pal.git_bg)));
    out.push_str(&format!("typeset -g _TE_T_DUR={}\n", zsh_fg_ansi_literal(pal.dur_text)));
    out.push_str(&format!("typeset -g _TE_B_DUR={}\n", zsh_bg_fg_ansi_literal(pal.dur_bg, pal.dur_fg)));
    out.push_str(&format!("typeset -g _TE_BG_DUR={}\n", zsh_bg_ansi_literal(pal.dur_bg)));
    out.push_str(&format!("typeset -g _TE_BFG_DUR={}\n", zsh_fg_ansi_literal(pal.dur_bg)));
    out.push_str(&format!("typeset -g _TE_T_META={}\n", zsh_fg_ansi_literal(pal.meta_text)));
    out.push_str(&format!("typeset -g _TE_B_META={}\n", zsh_bg_fg_ansi_literal(pal.meta_bg, pal.meta_fg)));
    out.push_str(&format!("typeset -g _TE_BG_META={}\n", zsh_bg_ansi_literal(pal.meta_bg)));
    out.push_str(&format!("typeset -g _TE_BFG_META={}\n", zsh_fg_ansi_literal(pal.meta_bg)));
    out.push_str(&format!("typeset -g _TE_T_OS={}\n", zsh_fg_ansi_literal(pal.os_text)));
    out.push_str(&format!("typeset -g _TE_T_ACCENT={}\n", zsh_fg_ansi_literal(pal.accent)));
    out.push_str(&format!("typeset -g _TE_T_MUTED={}\n", zsh_fg_ansi_literal(pal.muted)));
    out.push_str(&format!("typeset -g _TE_T_ERR={}\n", zsh_fg_ansi_literal(pal.error)));
    out.push_str(&format!("typeset -g _TE_B_ERR={}\n", zsh_bg_fg_ansi_literal(pal.error, Rgb(0xFF, 0xFF, 0xFF))));
    out.push_str(&format!("typeset -g _TE_BG_ERR={}\n", zsh_bg_ansi_literal(pal.error)));
    out.push_str(&format!("typeset -g _TE_BFG_ERR={}\n", zsh_fg_ansi_literal(pal.error)));
    out.push_str(&format!("typeset -g _TE_T_GLYPH_ERR={}\n", zsh_fg_ansi_literal(pal.error)));
    out.push_str(&format!("typeset -g _TE_FG_LEADER={}\n", zsh_fg_ansi_literal(pal.leader)));
    out.push_str("typeset -g _TE_BOLD=$'%{\\033[1m%}'\n");
    out.push_str("typeset -g _TE_RST=$'%{\\033[0m%}'\n");
    out.push_str("typeset -g _TE_OSC133A=$'%{\\033]133;A\\007%}'\n");
    out.push_str("typeset -g _TE_OSC133B=$'%{\\033]133;B\\007%}'\n\n");

    if needs_git_dirty {
        out.push_str("typeset -g _TERM_EMU_GIT_CACHE_ROOT=\"${_TERM_EMU_GIT_CACHE_ROOT:-}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_CACHE_KEY=\"${_TERM_EMU_GIT_CACHE_KEY:-}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_CACHE_AHEAD=\"${_TERM_EMU_GIT_CACHE_AHEAD:-0}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_CACHE_MOD=\"${_TERM_EMU_GIT_CACHE_MOD:-0}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_CACHE_UNTRACKED=\"${_TERM_EMU_GIT_CACHE_UNTRACKED:-0}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_ASYNC_FD=\"${_TERM_EMU_GIT_ASYNC_FD:-}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_ASYNC_ROOT=\"${_TERM_EMU_GIT_ASYNC_ROOT:-}\"\n");
        out.push_str("typeset -g _TERM_EMU_GIT_ASYNC_KEY=\"${_TERM_EMU_GIT_ASYNC_KEY:-}\"\n\n");
    }

    // Pure-zsh millisecond timestamp helper via EPOCHREALTIME
    out.push_str(
        r#"_term_emu_now_ms() {
  if [[ -n "${EPOCHREALTIME:-}" ]]; then
    local _s="${EPOCHREALTIME%.*}"
    local _f="${EPOCHREALTIME#*.}"
    _f="${_f:0:3}"
    while (( ${#_f} < 3 )); do _f="${_f}0"; done
    REPLY=$(( _s * 1000 + 10#${_f} ))
  else
    REPLY=0
  fi
}

_term_emu_should_render_native() {
  (( _TERM_EMU_PROMPT_ENABLED )) || return 1
  if (( _TERM_EMU_PROMPT_P10K_DEFER )) && [[ -f "${HOME}/.p10k.zsh" ]]; then
    return 1
  fi
  return 0
}
"#,
    );

    if needs_git {
        out.push_str(
            r#"
_term_emu_git_detect() {
  _te_repo_root=""
  _te_git_dir=""
  _te_git_branch=""
  local _d="$PWD"
  while true; do
    if [[ -d "$_d/.git" ]]; then
      _te_repo_root="$_d"
      _te_git_dir="$_d/.git"
      break
    elif [[ -f "$_d/.git" ]]; then
      local _gd_line=""
      IFS= read -r _gd_line < "$_d/.git" 2>/dev/null
      if [[ "$_gd_line" == 'gitdir: '* ]]; then
        local _gd="${_gd_line#gitdir: }"
        if [[ "$_gd" == /* ]]; then
          _te_git_dir="$_gd"
        else
          _te_git_dir="$_d/$_gd"
        fi
        _te_repo_root="$_d"
        break
      fi
    fi
    [[ "$_d" == '/' || -z "$_d" ]] && break
    _d="${_d:h}"
  done
  if [[ -n "$_te_git_dir" && -r "$_te_git_dir/HEAD" ]]; then
    local _head=""
    IFS= read -r _head < "$_te_git_dir/HEAD" 2>/dev/null
    if [[ "$_head" == 'ref: refs/heads/'* ]]; then
      _te_git_branch="${_head#ref: refs/heads/}"
    elif [[ "$_head" == 'ref: '* ]]; then
      _te_git_branch="${_head#ref: }"
    elif [[ -n "$_head" ]]; then
      _te_git_branch="${_head[1,7]}"
    fi
  fi
}
"#,
        );
    }

    if needs_git_dirty {
        out.push_str(
            r#"
_term_emu_git_async_cb() {
  local _fd=$1
  zle -F "$_fd" 2>/dev/null
  local _line="" _ahead=0 _mod=0 _untracked=0
  while IFS= read -r -u "$_fd" _line; do
    if [[ "$_line" == '## '* ]]; then
      if [[ "$_line" == *'[ahead '* ]]; then
        local _a="${_line#*\[ahead }"
        _a="${_a%%[,\] ]*}"
        [[ "$_a" == <-> ]] && _ahead=$_a
      fi
    elif [[ "${_line[1,2]}" == '??' ]]; then
      (( _untracked++ ))
    elif (( ${#_line} >= 2 )) && [[ "${_line[1,2]}" != '  ' ]]; then
      (( _mod++ ))
    fi
  done
  exec {_fd}<&-
  _TERM_EMU_GIT_ASYNC_FD=""
  if [[ "$_TERM_EMU_GIT_ASYNC_ROOT" == "$_TERM_EMU_GIT_CACHE_ROOT" || -z "$_TERM_EMU_GIT_CACHE_ROOT" ]]; then
    _TERM_EMU_GIT_CACHE_ROOT="$_TERM_EMU_GIT_ASYNC_ROOT"
    _TERM_EMU_GIT_CACHE_KEY="$_TERM_EMU_GIT_ASYNC_KEY"
    _TERM_EMU_GIT_CACHE_AHEAD=$_ahead
    _TERM_EMU_GIT_CACHE_MOD=$_mod
    _TERM_EMU_GIT_CACHE_UNTRACKED=$_untracked
    _term_emu_build_prompt "${_TERM_EMU_LAST_EC:-0}" "${_TERM_EMU_LAST_DUR_MS:-0}" 0
    zle && zle reset-prompt 2>/dev/null
  fi
}

_term_emu_git_refresh_async() {
  local _root="$1" _key="$2"
  [[ -o interactive ]] || return 0
  (( $+builtins[zle] )) || return 0
  if [[ -n "$_TERM_EMU_GIT_ASYNC_FD" ]]; then
    zle -F "$_TERM_EMU_GIT_ASYNC_FD" 2>/dev/null
    exec {_TERM_EMU_GIT_ASYNC_FD}<&- 2>/dev/null
    _TERM_EMU_GIT_ASYNC_FD=""
  fi
  _TERM_EMU_GIT_ASYNC_ROOT="$_root"
  _TERM_EMU_GIT_ASYNC_KEY="$_key"
  local _fd=""
  exec {_fd}< <(git --no-optional-locks -C "$_root" status --porcelain=v1 --branch --no-renames --untracked-files=normal 2>/dev/null)
  _TERM_EMU_GIT_ASYNC_FD="$_fd"
  zle -F "$_fd" _term_emu_git_async_cb 2>/dev/null
}
"#,
        );
    }

    // Pure-zsh prompt builder
    out.push_str("\n_term_emu_build_prompt() {\n");
    out.push_str("  emulate -L zsh\n");
    out.push_str("  setopt extended_glob\n");
    out.push_str("  local _ec=\"${1:-0}\" _dur_ms=\"${2:-0}\" _allow_async=\"${3:-0}\"\n");
    out.push_str("  local _cols=\"${COLUMNS:-80}\"\n");
    out.push_str("  (( _cols < 1 )) && _cols=80\n");

    out.push_str("  local _te_repo_root=\"\" _te_git_dir=\"\" _te_git_branch=\"\"\n");
    if needs_git {
        out.push_str("  _term_emu_git_detect\n");
    }

    if needs_dir {
        out.push_str("  local _te_full_pwd=\"$PWD\"\n");
        out.push_str("  if [[ -n \"${HOME:-}\" ]]; then\n");
        out.push_str("    if [[ \"$PWD\" == \"$HOME\" ]]; then\n");
        out.push_str("      _te_full_pwd='~'\n");
        out.push_str("    elif [[ \"$PWD\" == \"$HOME\"/* ]]; then\n");
        out.push_str("      _te_full_pwd=\"~/${PWD#$HOME/}\"\n");
        out.push_str("    fi\n");
        out.push_str("  fi\n");
        out.push_str("  local _te_dir_txt=\"$_te_full_pwd\"\n");
        match prompt.directory_style {
            PromptDirectoryStyle::FullPath => {}
            PromptDirectoryStyle::FromRepo => {
                out.push_str("  if [[ -n \"$_te_repo_root\" ]]; then\n");
                out.push_str("    if [[ \"$PWD\" == \"$_te_repo_root\" ]]; then\n");
                out.push_str("      _te_dir_txt=\"${_te_repo_root:t}\"\n");
                out.push_str("    elif [[ \"$PWD\" == \"$_te_repo_root\"/* ]]; then\n");
                out.push_str("      _te_dir_txt=\"${_te_repo_root:t}/${PWD#$_te_repo_root/}\"\n");
                out.push_str("    fi\n");
                out.push_str("  fi\n");
            }
            PromptDirectoryStyle::LastThree => {
                out.push_str("  if [[ \"$_te_full_pwd\" != '/' && \"$_te_full_pwd\" != '~' ]]; then\n");
                out.push_str("    local -a _te_dp=(${(s:/:)_te_full_pwd})\n");
                out.push_str("    if (( ${#_te_dp} > 3 )); then\n");
                out.push_str("      _te_dir_txt=\"…/${(j:/:)_te_dp[-3,-1]}\"\n");
                out.push_str("    fi\n");
                out.push_str("  fi\n");
            }
            PromptDirectoryStyle::LastOnly => {
                out.push_str("  if [[ -n \"${HOME:-}\" && \"$PWD\" == \"$HOME\" ]]; then\n");
                out.push_str("    _te_dir_txt='~'\n");
                out.push_str("  else\n");
                out.push_str("    _te_dir_txt=\"${PWD:t}\"\n");
                out.push_str("    [[ -z \"$_te_dir_txt\" ]] && _te_dir_txt='/'\n");
                out.push_str("  fi\n");
            }
        }
    }

    if has_seg(PromptSegment::Git) {
        out.push_str("  local _te_git_txt=\"\"\n");
        out.push_str("  if [[ -n \"$_te_git_branch\" ]]; then\n");
        if needs_git_dirty {
            out.push_str("    local _ga=0 _gm=0 _gu=0\n");
            out.push_str("    local -A _te_idx_st _te_head_st\n");
            out.push_str("    local _idx_m=\"0\" _head_m=\"0\"\n");
            out.push_str("    if (( $+builtins[zstat] )); then\n");
            out.push_str("      zstat -H _te_idx_st \"$_te_git_dir/index\" 2>/dev/null && _idx_m=\"${_te_idx_st[mtime]:-0}\"\n");
            out.push_str("      zstat -H _te_head_st \"$_te_git_dir/HEAD\" 2>/dev/null && _head_m=\"${_te_head_st[mtime]:-0}\"\n");
            out.push_str("    fi\n");
            out.push_str("    local _cur_gkey=\"${_te_repo_root}|${_idx_m}|${_head_m}\"\n");
            out.push_str("    if [[ \"$_TERM_EMU_GIT_CACHE_ROOT\" == \"$_te_repo_root\" ]]; then\n");
            out.push_str("      _ga=$_TERM_EMU_GIT_CACHE_AHEAD\n");
            out.push_str("      _gm=$_TERM_EMU_GIT_CACHE_MOD\n");
            out.push_str("      _gu=$_TERM_EMU_GIT_CACHE_UNTRACKED\n");
            out.push_str("    else\n");
            out.push_str("      _TERM_EMU_GIT_CACHE_ROOT=\"$_te_repo_root\"\n");
            out.push_str("      _TERM_EMU_GIT_CACHE_KEY=\"\"\n");
            out.push_str("      _TERM_EMU_GIT_CACHE_AHEAD=0\n");
            out.push_str("      _TERM_EMU_GIT_CACHE_MOD=0\n");
            out.push_str("      _TERM_EMU_GIT_CACHE_UNTRACKED=0\n");
            out.push_str("    fi\n");
            out.push_str("    if (( _allow_async )) && [[ \"$_TERM_EMU_GIT_CACHE_KEY\" != \"$_cur_gkey\" ]]; then\n");
            out.push_str("      _term_emu_git_refresh_async \"$_te_repo_root\" \"$_cur_gkey\"\n");
            out.push_str("    fi\n");
            match prompt.git_style {
                PromptGitStyle::Counts => {
                    out.push_str("    _te_git_txt=\"$_te_git_branch\"\n");
                    out.push_str("    (( _ga > 0 )) && _te_git_txt+=\" ↑${_ga}\"\n");
                    out.push_str("    (( _gm > 0 )) && _te_git_txt+=\" !${_gm}\"\n");
                    out.push_str("    (( _gu > 0 )) && _te_git_txt+=\" ?${_gu}\"\n");
                }
                PromptGitStyle::Symbols => {
                    out.push_str("    local _gs=\"\"\n");
                    out.push_str("    (( _gm > 0 )) && _gs+='!'\n");
                    out.push_str("    (( _ga > 0 )) && _gs+='↑'\n");
                    out.push_str("    (( _gu > 0 )) && _gs+='?'\n");
                    out.push_str("    if [[ -n \"$_gs\" ]]; then _te_git_txt=\"${_te_git_branch} [${_gs}]\"; else _te_git_txt=\"$_te_git_branch\"; fi\n");
                }
                PromptGitStyle::Compact => {
                    out.push_str("    if (( _ga > 0 || _gm > 0 || _gu > 0 )); then _te_git_txt=\"${_te_git_branch} *\"; else _te_git_txt=\"$_te_git_branch\"; fi\n");
                }
                PromptGitStyle::GitParen => {
                    out.push_str("    if (( _ga > 0 || _gm > 0 || _gu > 0 )); then _te_git_txt=\"git:(${_te_git_branch})*\"; else _te_git_txt=\"git:(${_te_git_branch})\"; fi\n");
                }
                PromptGitStyle::BranchOnly => {
                    out.push_str("    _te_git_txt=\"$_te_git_branch\"\n");
                }
            }
        } else {
            out.push_str("    _te_git_txt=\"$_te_git_branch\"\n");
        }
        out.push_str("  fi\n");
    }

    // Collect configured left & right segments
    out.push_str("  local -a _te_l_kinds _te_l_txts _te_l_styles _te_l_words _te_l_bfgs _te_l_bgs\n");
    out.push_str("  local -a _te_r_kinds _te_r_txts _te_r_styles _te_r_words _te_r_bfgs _te_r_bgs\n");
    out.push_str("  local _te_seg_txt=\"\" _te_seg_style=\"\" _te_seg_bfg=\"\" _te_seg_bg=\"\"\n");

    for &seg in &prompt.left_segments {
        emit_zsh_segment_collector(&mut out, seg, prompt, "_te_l", false);
    }
    for &seg in &prompt.right_segments {
        emit_zsh_segment_collector(&mut out, seg, prompt, "_te_r", true);
    }

    // Width calculation & overflow fitting purely in zsh
    let sep_kind = match (is_blocks, prompt.separators) {
        (true, _) | (false, PromptSeparator::Space) => "space",
        (false, PromptSeparator::Dot) => "dot",
        (false, PromptSeparator::Bar) => "bar",
        (false, PromptSeparator::Words) => "words",
    };

    // Per-side width helper for blocks vs text (exact column parity with Rust renderer).
    let (block_per_seg_extra, block_gap_w, block_group_fixed_w) = if is_blocks {
        match prompt.shape {
            PromptShape::Square => (2usize, 0usize, 0usize),
            PromptShape::Chips => (2, 1, 0),
            PromptShape::Rounded => {
                if prompt.icons {
                    (3, 0, 1) // n*(w+2) + (n-1) + 2 = sum(w) + 3n + 1
                } else {
                    (2, 0, 2) // n*(w+2) + 2 outer soft spaces
                }
            }
            PromptShape::Pill => {
                if prompt.icons {
                    (2, 1, 0) // cap + text + cap = w + 2, 1-space gap
                } else {
                    (4, 1, 0) // "(" + " text " + ")" = w + 4, 1-space gap
                }
            }
            PromptShape::Arrow | PromptShape::Slanted => (3, 0, 0), // w + 2 + 1 cap per seg
            PromptShape::Fade => (2, 0, 6),                         // ░▒▓ + segs + ▓▒░
        }
    } else {
        (0, 0, 0)
    };

    out.push_str(&format!(
        r#"
  local _te_frame_w={frame_overhead}
  local _te_has_tr={has_tr}
  local _te_is_blocks={is_blk}
  local _te_blk_extra={block_per_seg_extra}
  local _te_blk_gap={block_gap_w}
  local _te_blk_fixed={block_group_fixed_w}
  local _te_sep_kind='{sep_kind}'
  local _te_lw=0 _te_rw=0 _te_i=0 _te_n=0 _te_need=0

  _te_calc_widths() {{
    _te_lw=0
    _te_rw=0
    local _k=1 _w=0 _sw=0
    local _ln=${{#_te_l_txts}}
    local _rn=${{#_te_r_txts}}
    if (( _te_is_blocks )); then
      if (( _ln > 0 )); then
        (( _te_lw += _te_blk_fixed ))
        for (( _k=1; _k<=_ln; _k++ )); do
          (( _k > 1 )) && (( _te_lw += _te_blk_gap ))
          _w=${{(m)#_te_l_txts[_k]}}
          (( _te_lw += _w + _te_blk_extra ))
        done
      fi
      if (( _rn > 0 )); then
        (( _te_rw += _te_blk_fixed ))
        for (( _k=1; _k<=_rn; _k++ )); do
          (( _k > 1 )) && (( _te_rw += _te_blk_gap ))
          _w=${{(m)#_te_r_txts[_k]}}
          (( _te_rw += _w + _te_blk_extra ))
        done
      fi
    else
      for (( _k=1; _k<=_ln; _k++ )); do
        if (( _k > 1 )); then
          case "$_te_sep_kind" in
            space) _sw=1 ;;
            dot|bar) _sw=3 ;;
            words) _sw=$(( ${{(m)#_te_l_words[_k]}} + 2 )) ;;
          esac
          (( _te_lw += _sw ))
        fi
        _w=${{(m)#_te_l_txts[_k]}}
        (( _te_lw += _w ))
      done
      for (( _k=1; _k<=_rn; _k++ )); do
        if (( _k > 1 )); then
          case "$_te_sep_kind" in
            space) _sw=1 ;;
            dot|bar) _sw=3 ;;
            words) _sw=$(( ${{(m)#_te_r_words[_k]}} + 2 )) ;;
          esac
          (( _te_rw += _sw ))
        fi
        _w=${{(m)#_te_r_txts[_k]}}
        (( _te_rw += _w ))
      done
    fi
    _te_need=$(( _te_lw + _te_rw + _te_frame_w ))
    if (( _ln > 0 && (_rn > 0 || _te_has_tr) )); then
      (( _te_need += 1 ))
    fi
  }}

  _te_calc_widths
  # 1. Shorten directory to leaf if overflowing
  if (( _te_need > _cols )); then
    for (( _te_i=1; _te_i<=${{#_te_l_kinds}}; _te_i++ )); do
      if [[ "${{_te_l_kinds[_te_i]}}" == 'Directory' && "${{_te_l_txts[_te_i]}}" == */* ]]; then
        _te_l_txts[_te_i]="…/${{_te_l_txts[_te_i]:t}}"
        break
      fi
    done
    _te_calc_widths
  fi
  # 2. Drop right segments until line fits
  while (( ${{#_te_r_txts}} > 0 && _te_need > _cols )); do
    _te_r_kinds[-1]=()
    _te_r_txts[-1]=()
    _te_r_styles[-1]=()
    _te_r_words[-1]=()
    (( _te_is_blocks )) && _te_r_bfgs[-1]=() && _te_r_bgs[-1]=()
    _te_calc_widths
  done
  # 3. Clamp remaining left segments if ultra-narrow split
  while (( ${{#_te_l_txts}} > 1 && _te_need > _cols )); do
    _te_l_kinds[-1]=()
    _te_l_txts[-1]=()
    _te_l_styles[-1]=()
    _te_l_words[-1]=()
    (( _te_is_blocks )) && _te_l_bfgs[-1]=() && _te_l_bgs[-1]=()
    _te_calc_widths
  done

  local _te_left_ansi="" _te_right_ansi="" _te_esc="" _te_ln=${{#_te_l_txts}} _te_rn=${{#_te_r_txts}}
"#,
        has_tr = if has_top_right { 1 } else { 0 },
        is_blk = if is_blocks { 1 } else { 0 },
    ));

    if is_blocks {
        emit_zsh_block_group_renderer(&mut out, "_te_l", "_te_ln", "_te_left_ansi", prompt.shape, prompt.icons, false);
        emit_zsh_block_group_renderer(&mut out, "_te_r", "_te_rn", "_te_right_ansi", prompt.shape, prompt.icons, true);
    } else {
        out.push_str(
            r#"  for (( _te_i=1; _te_i<=_te_ln; _te_i++ )); do
    if (( _te_i > 1 )); then
      case "$_te_sep_kind" in
        space) _te_left_ansi+=' ' ;;
        dot) _te_left_ansi+="${_TE_T_MUTED} · ${_TE_RST}" ;;
        bar) _te_left_ansi+="${_TE_T_MUTED} │ ${_TE_RST}" ;;
        words) _te_left_ansi+="${_TE_T_MUTED} ${_te_l_words[_te_i]} ${_TE_RST}" ;;
      esac
    fi
    _te_esc="${_te_l_txts[_te_i]//\%/%%}"
    _te_left_ansi+="${_te_l_styles[_te_i]}${_te_esc}${_TE_RST}"
  done

  for (( _te_i=1; _te_i<=_te_rn; _te_i++ )); do
    if (( _te_i > 1 )); then
      case "$_te_sep_kind" in
        space) _te_right_ansi+=' ' ;;
        dot) _te_right_ansi+="${_TE_T_MUTED} · ${_TE_RST}" ;;
        bar) _te_right_ansi+="${_TE_T_MUTED} │ ${_TE_RST}" ;;
        words) _te_right_ansi+="${_TE_T_MUTED} ${_te_r_words[_te_i]} ${_TE_RST}" ;;
      esac
    fi
    _te_esc="${_te_r_txts[_te_i]//\%/%%}"
    _te_right_ansi+="${_te_r_styles[_te_i]}${_te_esc}${_TE_RST}"
  done
"#,
        );
    }

    out.push_str("\n  local _te_out=\"\"\n");
    out.push_str("  if (( _te_ln > 0 || _te_rn > 0 )); then\n");

    if !top_left.is_empty() {
        out.push_str(&format!(
            "    _te_out+=\"${{_TE_T_MUTED}}{}${{_TE_RST}}\"\n",
            top_left
        ));
    }
    out.push_str("    _te_out+=\"$_te_left_ansi\"\n");
    out.push_str("    if (( ${#_te_r_txts} > 0 || _te_has_tr )); then\n");
    out.push_str("      local _te_fill=$(( _cols - _te_lw - _te_rw - _te_frame_w ))\n");
    out.push_str("      if (( _te_fill >= 3 )); then\n");
    out.push_str("        local _te_sp=\"\"\n");
    out.push_str("        builtin printf -v _te_sp '%*s' $(( _te_fill - 2 )) ''\n");
    out.push_str("        _te_out+=\" ${_TE_FG_LEADER}${_te_sp// /·}${_TE_RST} \"\n");
    out.push_str("      elif (( _te_fill == 2 )); then\n");
    out.push_str("        _te_out+='  '\n");
    out.push_str("      elif (( _te_fill == 1 )); then\n");
    out.push_str("        _te_out+=' '\n");
    out.push_str("      fi\n");
    out.push_str("    fi\n");
    out.push_str("    _te_out+=\"$_te_right_ansi\"\n");
    if !top_right.is_empty() {
        out.push_str(&format!(
            "    _te_out+=\"${{_TE_T_MUTED}}{}${{_TE_RST}}\"\n",
            top_right
        ));
    }
    out.push_str("    _te_out+=$'\\n'\n");
    out.push_str("  fi\n\n");

    // Line 2: optional frame bottom + OSC 133;A + colored glyph + space + OSC 133;B
    if !bottom_left.is_empty() {
        out.push_str(&format!(
            "  _te_out+=\"${{_TE_T_MUTED}}{}${{_TE_RST}}\"\n",
            bottom_left
        ));
    }
    out.push_str("  local _te_g=\"${_TERM_EMU_PROMPT_GLYPH//\\%/%%}\"\n");
    out.push_str("  if (( _ec == 0 )); then\n");
    out.push_str("    _te_out+=\"${_TE_OSC133A}${_TE_T_ACCENT}${_te_g}${_TE_RST} ${_TE_OSC133B}\"\n");
    out.push_str("  else\n");
    out.push_str("    _te_out+=\"${_TE_OSC133A}${_TE_T_GLYPH_ERR}${_te_g}${_TE_RST} ${_TE_OSC133B}\"\n");
    out.push_str("  fi\n");
    out.push_str("  PROMPT=\"$_te_out\"\n");
    out.push_str("  RPROMPT=\"\"\n");
    out.push_str("}\n\n");

    // preexec, precmd (with zero-fork zstat live reload), TRAPWINCH (debounced via EPOCHREALTIME)
    out.push_str(
        r#"_term_emu_maybe_reload() {
  if [[ -n "${_TERM_EMU_PROMPT_FILE:-}" && -r "$_TERM_EMU_PROMPT_FILE" ]] && (( $+builtins[zstat] )); then
    local -a _te_st _te_in
    if zstat -A _te_st +mtime "$_TERM_EMU_PROMPT_FILE" 2>/dev/null; then
      zstat -A _te_in +inode "$_TERM_EMU_PROMPT_FILE" 2>/dev/null
      if [[ "${_te_st[1]}:${_te_in[1]:-0}" != "$_TERM_EMU_PROMPT_MTIME" ]]; then
        builtin source "$_TERM_EMU_PROMPT_FILE" 2>/dev/null
      fi
    fi
  fi
}

_term_emu_preexec() {
  _TERM_EMU_HAD_CMD=1
  _term_emu_now_ms
  _TERM_EMU_CMD_START_MS=$REPLY
  builtin printf '\033]133;C\007'
}

_term_emu_precmd() {
  local _ec=$?
  _term_emu_maybe_reload
  _TERM_EMU_LAST_EC=$_ec
  local _dur_ms=0
  if (( _TERM_EMU_HAD_CMD )); then
    builtin printf '\033]133;D;%d\007' "$_ec"
    if (( _TERM_EMU_CMD_START_MS > 0 )); then
      _term_emu_now_ms
      if (( REPLY > _TERM_EMU_CMD_START_MS )); then
        local _elapsed=$(( REPLY - _TERM_EMU_CMD_START_MS ))
        if (( _elapsed >= 100 )); then
          _dur_ms=$_elapsed
        fi
      fi
    fi
  fi
  _TERM_EMU_LAST_DUR_MS=$_dur_ms
  builtin printf '\033]7;file://%s%s\007' "${HOST:-localhost}" "$PWD"
  if _term_emu_should_render_native; then
    if (( _TERM_EMU_HAD_CMD && _TERM_EMU_PROMPT_BLANK_LINE )); then
      builtin printf '\n'
    fi
    _term_emu_build_prompt "$_ec" "$_dur_ms" 1
  else
    PROMPT="$_TERM_EMU_ORIG_PROMPT"
    RPROMPT="$_TERM_EMU_ORIG_RPROMPT"
  fi
  _TERM_EMU_HAD_CMD=0
  _TERM_EMU_CMD_START_MS=0
}

autoload -Uz add-zsh-hook 2>/dev/null
if (( $+functions[add-zsh-hook] )); then
  add-zsh-hook -d precmd _term_emu_precmd 2>/dev/null
  add-zsh-hook -d preexec _term_emu_preexec 2>/dev/null
  add-zsh-hook precmd _term_emu_precmd
  add-zsh-hook preexec _term_emu_preexec
fi

TRAPWINCH() {
  _term_emu_maybe_reload
  _term_emu_should_render_native || return 0
  _term_emu_now_ms
  if (( REPLY > 0 && _TERM_EMU_LAST_WINCH_MS > 0 && (REPLY - _TERM_EMU_LAST_WINCH_MS) < 100 )); then
    return 0
  fi
  _TERM_EMU_LAST_WINCH_MS=$REPLY
  _term_emu_build_prompt "${_TERM_EMU_LAST_EC:-0}" "${_TERM_EMU_LAST_DUR_MS:-0}" 0
  zle && zle reset-prompt 2>/dev/null
}
"#,
    );

    out
}

fn emit_zsh_block_group_renderer(
    out: &mut String,
    prefix: &str,
    len_var: &str,
    out_var: &str,
    shape: PromptShape,
    icons: bool,
    is_right: bool,
) {
    out.push_str(&format!("  if (( {len_var} > 0 )); then\n"));
    match shape {
        PromptShape::Square => {
            out.push_str(&format!(
                "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
            ));
            out.push_str(&format!(
                "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
            ));
            out.push_str(&format!(
                "      {out_var}+=\"${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}\"\n"
            ));
            out.push_str("    done\n");
        }
        PromptShape::Chips => {
            out.push_str(&format!(
                "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
            ));
            out.push_str(&format!(
                "      (( _te_i > 1 )) && {out_var}+=' '\n"
            ));
            out.push_str(&format!(
                "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
            ));
            out.push_str(&format!(
                "      {out_var}+=\"${{{prefix}_bfgs[_te_i]}}▐${{{prefix}_styles[_te_i]}}${{_te_esc}}${{_TE_RST}}${{{prefix}_bfgs[_te_i]}}▌${{_TE_RST}}\"\n"
            ));
            out.push_str("    done\n");
        }
        PromptShape::Rounded => {
            if icons {
                out.push_str(&format!(
                    "    {out_var}+=\"${{{prefix}_bfgs[1]}}\u{E0B6}\"\n"
                ));
                out.push_str(&format!(
                    "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
                ));
                out.push_str("      if (( _te_i > 1 )); then\n");
                if is_right {
                    out.push_str(&format!(
                        "        {out_var}+=\"${{{prefix}_bgs[_te_i-1]}}${{{prefix}_bfgs[_te_i]}}\u{E0B6}\"\n"
                    ));
                } else {
                    out.push_str(&format!(
                        "        {out_var}+=\"${{{prefix}_bgs[_te_i]}}${{{prefix}_bfgs[_te_i-1]}}\u{E0B4}\"\n"
                    ));
                }
                out.push_str("      fi\n");
                out.push_str(&format!(
                    "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
                ));
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}\"\n"
                ));
                out.push_str("    done\n");
                out.push_str(&format!(
                    "    {out_var}+=\"${{{prefix}_bfgs[{len_var}]}}\u{E0B4}${{_TE_RST}}\"\n"
                ));
            } else {
                out.push_str(&format!(
                    "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
                ));
                out.push_str(&format!(
                    "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
                ));
                out.push_str("      local _te_lp=' ' _te_rp=' '\n");
                out.push_str("      (( _te_i == 1 )) && _te_lp='  '\n");
                out.push_str(&format!("      (( _te_i == {len_var} )) && _te_rp='  '\n"));
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_styles[_te_i]}}${{_te_lp}}${{_te_esc}}${{_te_rp}}${{_TE_RST}}\"\n"
                ));
                out.push_str("    done\n");
            }
        }
        PromptShape::Pill => {
            out.push_str(&format!(
                "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
            ));
            out.push_str(&format!("      (( _te_i > 1 )) && {out_var}+=' '\n"));
            out.push_str(&format!(
                "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
            ));
            if icons {
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_bfgs[_te_i]}}\u{E0B6}${{{prefix}_styles[_te_i]}}${{_te_esc}}${{_TE_RST}}${{{prefix}_bfgs[_te_i]}}\u{E0B4}${{_TE_RST}}\"\n"
                ));
            } else {
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_bfgs[_te_i]}}(${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}${{{prefix}_bfgs[_te_i]}})${{_TE_RST}}\"\n"
                ));
            }
            out.push_str("    done\n");
        }
        PromptShape::Arrow | PromptShape::Slanted => {
            let (cap_right, cap_left) = match (shape, icons) {
                (PromptShape::Arrow, true) => ("\u{E0B0}", "\u{E0B2}"),
                (PromptShape::Arrow, false) => ("▸", "◂"),
                (PromptShape::Slanted, true) => ("\u{E0B8}", "\u{E0BA}"),
                (PromptShape::Slanted, false) => ("/", "/"),
                _ => unreachable!(),
            };
            if is_right {
                out.push_str(&format!(
                    "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
                ));
                out.push_str("      if (( _te_i == 1 )); then\n");
                out.push_str(&format!(
                    "        {out_var}+=\"${{{prefix}_bfgs[1]}}{cap_left}\"\n"
                ));
                out.push_str("      else\n");
                out.push_str(&format!(
                    "        {out_var}+=\"${{{prefix}_bgs[_te_i-1]}}${{{prefix}_bfgs[_te_i]}}{cap_left}\"\n"
                ));
                out.push_str("      fi\n");
                out.push_str(&format!(
                    "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
                ));
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}\"\n"
                ));
                out.push_str("    done\n");
            } else {
                out.push_str(&format!(
                    "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
                ));
                out.push_str("      if (( _te_i > 1 )); then\n");
                out.push_str(&format!(
                    "        {out_var}+=\"${{{prefix}_bgs[_te_i]}}${{{prefix}_bfgs[_te_i-1]}}{cap_right}\"\n"
                ));
                out.push_str("      fi\n");
                out.push_str(&format!(
                    "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
                ));
                out.push_str(&format!(
                    "      {out_var}+=\"${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}\"\n"
                ));
                out.push_str("    done\n");
                out.push_str(&format!(
                    "    {out_var}+=\"${{{prefix}_bfgs[{len_var}]}}{cap_right}${{_TE_RST}}\"\n"
                ));
            }
        }
        PromptShape::Fade => {
            out.push_str(&format!(
                "    {out_var}+=\"${{{prefix}_bfgs[1]}}░▒▓\"\n"
            ));
            out.push_str(&format!(
                "    for (( _te_i=1; _te_i<={len_var}; _te_i++ )); do\n"
            ));
            out.push_str(&format!(
                "      _te_esc=\"${{{prefix}_txts[_te_i]//\\%/%%}}\"\n"
            ));
            out.push_str(&format!(
                "      {out_var}+=\"${{{prefix}_styles[_te_i]}} ${{_te_esc}} ${{_TE_RST}}\"\n"
            ));
            out.push_str("    done\n");
            out.push_str(&format!(
                "    {out_var}+=\"${{{prefix}_bfgs[{len_var}]}}▓▒░${{_TE_RST}}\"\n"
            ));
        }
    }
    out.push_str("  fi\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_zsh_and_ansi(s: &str) -> String {
        let mut out = String::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && bytes.get(i + 1) == Some(&b'{') {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'%' && bytes[i + 1] == b'}') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == b'%' && bytes.get(i + 1) == Some(&b'%') {
                out.push('%');
                i += 2;
                continue;
            }
            if bytes[i] == 0x1b {
                i += 1;
                if bytes.get(i) == Some(&b'[') {
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    i = (i + 1).min(bytes.len());
                    continue;
                } else if bytes.get(i) == Some(&b']') {
                    i += 1;
                    while i < bytes.len() && bytes[i] != 0x07 {
                        i += 1;
                    }
                    i = (i + 1).min(bytes.len());
                    continue;
                }
            }
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn sample_ctx() -> PromptRenderContext {
        PromptRenderContext {
            cwd: PathBuf::from("/Users/justin/dev-workspace"),
            home_dir: Some(PathBuf::from("/Users/justin")),
            repo_root: Some(PathBuf::from("/Users/justin/dev-workspace")),
            cols: 90,
            exit_code: 0,
            duration_ms: 0,
            shell: "zsh".to_string(),
            host: "mbp".to_string(),
            user: "justin".to_string(),
            git_branch: Some("main".to_string()),
            git_ahead: 0,
            git_modified: 0,
            git_untracked: 0,
            aws_profile: Some("dev-profile".to_string()),
            aws_region: None,
            gcloud_context: None,
            python_venv: None,
            node_version: None,
            rust_version: None,
            clock_hms: (14, 11, 15),
        }
    }

    #[test]
    fn should_use_native_prompt_handles_enabled_and_p10k_presence() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = TerminalPromptSettings::default();

        // Default preset (Classic) + enabled => true
        assert!(should_use_native_prompt(&settings, Some(dir.path())));

        // Disabled => false regardless of preset
        settings.enabled = false;
        assert!(!should_use_native_prompt(&settings, Some(dir.path())));

        // P10kConfig without ~/.p10k.zsh => STILL true (never regress to user@host %)
        settings.enabled = true;
        settings.preset = PromptPreset::P10kConfig;
        assert!(should_use_native_prompt(&settings, Some(dir.path())));
        assert!(should_use_native_prompt(&settings, None));

        // P10kConfig WITH ~/.p10k.zsh => false (defer to user's p10k config)
        std::fs::write(dir.path().join(".p10k.zsh"), "# p10k\n").unwrap();
        assert!(!should_use_native_prompt(&settings, Some(dir.path())));

        // Any other preset WITH ~/.p10k.zsh => true
        settings.preset = PromptPreset::Tern;
        assert!(should_use_native_prompt(&settings, Some(dir.path())));
    }

    #[test]
    fn config_roundtrip_and_bounded_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native-prompt.json");

        let mut prompt = TerminalPromptSettings::default();
        prompt.apply_preset(PromptPreset::TokyoNight);
        prompt.custom_prompt_glyph = "»".to_string();

        write_native_prompt_config_to(&path, &prompt).unwrap();
        let loaded = read_native_prompt_config_from(&path);
        assert_eq!(loaded, prompt);

        // Oversized (>64 KiB) file safely falls back to Default
        let oversized = vec![b' '; (MAX_PROMPT_CONFIG_BYTES as usize) + 128];
        std::fs::write(&path, oversized).unwrap();
        let fallback = read_native_prompt_config_from(&path);
        assert_eq!(fallback, TerminalPromptSettings::default());
    }

    #[test]
    fn renders_two_line_tern_prompt_with_exact_width_and_zsh_wrapping() {
        let prompt = TerminalPromptSettings {
            blank_line: false,
            ..Default::default()
        };
        let ctx = sample_ctx();

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        assert!(!rendered.starts_with('\n'));
        assert!(rendered.contains("%{\x1b]133;A\x07%}"));
        assert!(rendered.contains("%{\x1b]133;B\x07%}"));
        assert!(rendered.contains("%{\x1b[38;2;"));
        assert!(rendered.contains("%{\x1b[0m%}"));

        let visible = strip_zsh_and_ansi(&rendered);
        let lines: Vec<&str> = visible.split('\n').collect();
        assert_eq!(lines.len(), 2, "expected 2-line prompt, got: {visible:?}");
        assert_eq!(
            display_width(lines[0]),
            ctx.cols,
            "line 1 must align to exact terminal columns: {:?}",
            lines[0]
        );
        assert!(lines[0].contains("~/dev-workspace"));
        assert!(lines[0].contains("main"));
        assert!(lines[0].contains("aws dev-profile"));
        assert!(lines[0].contains("14:11:15"));
        assert!(lines[0].contains("···"));
        assert_eq!(lines[1], "❯ ");

        // Unwrapped mode omits %{...%}
        let raw = render_ansi_prompt(&prompt, &ctx, false);
        assert!(!raw.contains("%{"));
        assert!(!raw.contains("%}"));
        assert!(raw.contains("\x1b]133;A\x07"));
    }

    #[test]
    fn error_exit_code_turns_glyph_coral_red_and_shows_exit_status() {
        let prompt = TerminalPromptSettings::default();
        let mut ctx = sample_ctx();
        ctx.exit_code = 127;

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        let red_seq = format!(
            "\x1b[38;2;{};{};{}m",
            ERROR_CORAL_RGB.0, ERROR_CORAL_RGB.1, ERROR_CORAL_RGB.2
        );
        assert!(rendered.contains(&red_seq));

        let visible = strip_zsh_and_ansi(&rendered);
        assert!(visible.contains("✗ 127"));
    }

    #[test]
    fn blocks_vs_text_and_frames_and_separators_and_styles() {
        let mut ctx = sample_ctx();
        ctx.cwd = PathBuf::from("/Users/justin/dev-workspace/crates/term_core");
        ctx.git_ahead = 2;
        ctx.git_modified = 3;
        ctx.git_untracked = 1;
        ctx.duration_ms = 1_250;
        ctx.cols = 110;

        // Blocks mode emits 48;2; background escapes
        let blocks_prompt = TerminalPromptSettings {
            fill: PromptFill::Blocks,
            frame: PromptFrame::Rounded,
            blank_line: false,
            ..Default::default()
        };
        let blocks_out = render_ansi_prompt(&blocks_prompt, &ctx, false);
        assert!(blocks_out.contains("\x1b[48;2;"));
        let blocks_vis = strip_zsh_and_ansi(&blocks_out);
        let lines: Vec<&str> = blocks_vis.split('\n').collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("╭─ "));
        assert!(lines[0].ends_with(" ─╮"));
        assert_eq!(display_width(lines[0]), ctx.cols);
        assert!(lines[1].starts_with("╰─ ❯ "));

        // Square frame + Words separator + Symbols git + FromRepo dir + Hour12 clock
        let words_prompt = TerminalPromptSettings {
            fill: PromptFill::Text,
            frame: PromptFrame::Square,
            separators: PromptSeparator::Words,
            git_style: PromptGitStyle::Symbols,
            directory_style: PromptDirectoryStyle::FromRepo,
            clock_style: PromptClockStyle::Hour12,
            blank_line: false,
            ..Default::default()
        };
        let words_out = render_ansi_prompt(&words_prompt, &ctx, false);
        assert!(!words_out.contains("\x1b[48;2;"));
        let words_vis = strip_zsh_and_ansi(&words_out);
        let wlines: Vec<&str> = words_vis.split('\n').collect();
        assert!(wlines[0].starts_with("┌─ "));
        assert!(wlines[0].ends_with(" ─┐"));
        assert!(wlines[0].contains("dev-workspace/crates/term_core"));
        assert!(wlines[0].contains(" on main [!↑?]"));
        assert!(wlines[0].contains(" took 1.2s") || wlines[0].contains(" took 1.3s"));
        assert!(wlines[0].contains("2:11 PM"));
        assert!(wlines[1].starts_with("└─ ❯ "));
        assert_eq!(display_width(wlines[0]), ctx.cols);

        // Bar separator + GitParen + LastOnly + Hour24
        let bar_prompt = TerminalPromptSettings {
            separators: PromptSeparator::Bar,
            git_style: PromptGitStyle::GitParen,
            directory_style: PromptDirectoryStyle::LastOnly,
            clock_style: PromptClockStyle::Hour24,
            ..Default::default()
        };
        let bar_vis = strip_zsh_and_ansi(&render_ansi_prompt(&bar_prompt, &ctx, false));
        assert!(bar_vis.contains(" │ "));
        assert!(bar_vis.contains("term_core"));
        assert!(bar_vis.contains("git:(main)*"));
        assert!(bar_vis.contains("14:11"));
        assert!(!bar_vis.contains("14:11:15"));
    }

    #[test]
    fn escapes_literal_percent_in_zsh_mode_without_breaking_alignment() {
        let prompt = TerminalPromptSettings {
            blank_line: false,
            ..Default::default()
        };
        let mut ctx = sample_ctx();
        ctx.cwd = PathBuf::from("/Users/justin/100%done");
        ctx.cols = 88;

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        assert!(rendered.contains("100%%done"));
        let visible = strip_zsh_and_ansi(&rendered);
        let line1 = visible.lines().next().unwrap();
        assert!(line1.contains("100%done"));
        assert_eq!(display_width(line1), ctx.cols);
    }

    #[test]
    fn all_presets_and_color_schemes_emit_zero_nerd_font_pua_glyphs() {
        let mut ctx = sample_ctx();
        ctx.exit_code = 1;
        ctx.duration_ms = 2_400;
        ctx.node_version = Some("v22.1.0".to_string());
        ctx.rust_version = Some("1.84.0".to_string());
        ctx.python_venv = Some(".venv".to_string());

        let is_powerline_shape_cap = |c: char| {
            matches!(
                c,
                '\u{E0B0}' | '\u{E0B2}' | '\u{E0B4}' | '\u{E0B6}' | '\u{E0B8}' | '\u{E0BA}' | '\u{E0BC}'
            )
        };

        for preset in PromptPreset::ALL {
            let mut prompt = TerminalPromptSettings::default();
            prompt.apply_preset(*preset);
            prompt.left_segments = vec![
                PromptSegment::OsIcon,
                PromptSegment::Directory,
                PromptSegment::Git,
                PromptSegment::CommandDuration,
            ];
            prompt.right_segments = vec![
                PromptSegment::ExitStatus,
                PromptSegment::NodeVersion,
                PromptSegment::RustVersion,
                PromptSegment::PythonVenv,
                PromptSegment::Context,
                PromptSegment::Host,
                PromptSegment::Shell,
                PromptSegment::Clock,
            ];

            // With icons disabled, ZERO PUA glyphs may be emitted.
            let mut no_icons = prompt.clone();
            no_icons.icons = false;
            let rendered_no_icons = render_ansi_prompt(&no_icons, &ctx, true);
            for ch in rendered_no_icons.chars() {
                assert!(
                    !is_nerd_font_pua(ch),
                    "preset {preset:?} (icons=false) emitted PUA char U+{:04X}",
                    ch as u32
                );
            }

            // With icons enabled, only intentional Powerline block shape caps may appear.
            let rendered = render_ansi_prompt(&prompt, &ctx, true);
            for ch in rendered.chars() {
                assert!(
                    !is_nerd_font_pua(ch) || (prompt.fill == PromptFill::Blocks && is_powerline_shape_cap(ch)),
                    "preset {preset:?} emitted unexpected Nerd Font PUA char U+{:04X}",
                    ch as u32
                );
            }
        }

        for scheme in PromptColorScheme::ALL {
            for fill in PromptFill::ALL {
                let prompt = TerminalPromptSettings {
                    colors: *scheme,
                    fill: *fill,
                    icons: false,
                    ..Default::default()
                };
                let rendered = render_ansi_prompt(&prompt, &ctx, true);
                for ch in rendered.chars() {
                    assert!(
                        !is_nerd_font_pua(ch),
                        "scheme {scheme:?} ({fill:?}) emitted Nerd Font PUA char U+{:04X}",
                        ch as u32
                    );
                }
            }
        }
    }

    #[test]
    fn directory_git_clock_duration_and_porcelain_helpers() {
        let home = Path::new("/Users/justin");
        let repo = Path::new("/Users/justin/work/term-emu");
        let cwd = Path::new("/Users/justin/work/term-emu/crates/term_app");

        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::FullPath),
            "~/work/term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::FromRepo),
            "term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::LastThree),
            "…/term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::LastOnly),
            "term_app"
        );

        assert_eq!(
            format_prompt_git("main", 2, 3, 1, PromptGitStyle::Counts),
            "main ↑2 !3 ?1"
        );
        assert_eq!(
            format_prompt_git("main", 0, 1, 0, PromptGitStyle::Compact),
            "main *"
        );
        assert_eq!(
            format_prompt_git("main", 1, 2, 3, PromptGitStyle::BranchOnly),
            "main"
        );

        assert_eq!(format_clock_hms(14, 32, 8, PromptClockStyle::Hour24), "14:32");
        assert_eq!(
            format_clock_hms(14, 32, 8, PromptClockStyle::Hour24WithSeconds),
            "14:32:08"
        );
        assert_eq!(
            format_clock_hms(0, 5, 9, PromptClockStyle::Hour12),
            "12:05 AM"
        );

        assert_eq!(format_duration_compact(420), "420ms");
        assert_eq!(format_duration_compact(2_400), "2.4s");
        assert_eq!(format_duration_compact(65_000), "1m05s");
        assert_eq!(format_duration_compact(3_720_000), "1h02m");

        let sample = "## main...origin/main [ahead 2, behind 1]\n M a.rs\nA  b.rs\n?? c.txt\n";
        let (branch, ahead, modified, untracked) = parse_git_porcelain_summary(sample);
        assert_eq!(branch.as_deref(), Some("main"));
        assert_eq!(ahead, 2);
        assert_eq!(modified, 2);
        assert_eq!(untracked, 1);
    }

    #[test]
    fn narrow_or_zoomed_terminal_never_wraps_prompt_line_one() {
        let prompt = TerminalPromptSettings {
            fill: PromptFill::Blocks,
            frame: PromptFrame::Square,
            blank_line: false,
            left_segments: vec![
                PromptSegment::OsIcon,
                PromptSegment::Directory,
                PromptSegment::Git,
            ],
            right_segments: vec![
                PromptSegment::ExitStatus,
                PromptSegment::Context,
                PromptSegment::Clock,
            ],
            ..TerminalPromptSettings::default()
        };

        for cols in [36usize, 52, 68, 76, 90, 120] {
            let ctx = PromptRenderContext {
                cwd: PathBuf::from(
                    "/Users/test/term-emu/.worktrees/unified-titlebar-traffic-lights",
                ),
                home_dir: Some(PathBuf::from("/Users/test")),
                repo_root: Some(PathBuf::from(
                    "/Users/test/term-emu/.worktrees/unified-titlebar-traffic-lights",
                )),
                git_branch: Some("main".to_string()),
                git_modified: 2,
                git_untracked: 5,
                aws_profile: Some("dev-profile".to_string()),
                exit_code: 2,
                clock_hms: (15, 7, 19),
                cols,
                shell: "zsh".to_string(),
                ..PromptRenderContext::default()
            };

            let rendered = render_ansi_prompt(&prompt, &ctx, false);
            let line1 = rendered.lines().next().expect("line 1 present");
            let plain = strip_zsh_and_ansi(line1);
            let w = display_width(&plain);
            assert!(
                w <= cols,
                "prompt line 1 width {w} exceeded cols {cols}: {plain:?}"
            );
        }
    }

    #[test]
    fn zero_fork_zsh_prompt_script_has_no_binary_forks_emits_osc133_and_passes_zsh_syntax() {
        let mut prompt = TerminalPromptSettings::default();
        prompt.apply_preset(PromptPreset::Tern);
        prompt.left_segments = vec![
            PromptSegment::OsIcon,
            PromptSegment::Directory,
            PromptSegment::Git,
            PromptSegment::CommandDuration,
        ];
        prompt.right_segments = vec![
            PromptSegment::ExitStatus,
            PromptSegment::NodeVersion,
            PromptSegment::RustVersion,
            PromptSegment::PythonVenv,
            PromptSegment::Context,
            PromptSegment::Host,
            PromptSegment::Shell,
            PromptSegment::Clock,
        ];
        prompt.custom_prompt_glyph = "❯".to_string();

        let script = generate_zero_fork_zsh_prompt_script(&prompt);
        // Must NEVER fork $TERM_EMU_BIN or invoke --render-prompt
        assert!(!script.contains("TERM_EMU_BIN"));
        assert!(!script.contains("--render-prompt"));
        // Uses pure-zsh builtins
        assert!(script.contains("zmodload zsh/datetime"));
        assert!(script.contains("zmodload -F zsh/stat b:zstat"));
        assert!(script.contains("EPOCHREALTIME"));
        assert!(script.contains("_term_emu_git_detect"));
        // Emits full OSC 133 + OSC 7 protocol
        assert!(script.contains("\\033]133;A\\007"));
        assert!(script.contains("\\033]133;B\\007"));
        assert!(script.contains("\\033]133;C\\007"));
        assert!(script.contains("\\033]133;D;%d\\007"));
        assert!(script.contains("\\033]7;file://%s%s\\007"));
        // Debounces TRAPWINCH cleanly
        assert!(script.contains("TRAPWINCH()"));
        assert!(script.contains("_TERM_EMU_LAST_WINCH_MS"));

        // Verify syntax with real /bin/zsh -n if present
        let zsh_path = Path::new("/bin/zsh");
        if zsh_path.exists() {
            let dir = tempfile::tempdir().unwrap();
            let script_path = dir.path().join("native-prompt.zsh");
            write_zero_fork_zsh_prompt_script_to(&script_path, &prompt).unwrap();
            let out = Command::new(zsh_path)
                .args(["-n", script_path.to_str().unwrap()])
                .output()
                .expect("run zsh -n");
            assert!(
                out.status.success(),
                "zsh -n failed:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn zero_fork_zsh_script_handles_all_presets_glyphs_and_branch_only_mode() {
        let zsh_path = Path::new("/bin/zsh");
        let dir = tempfile::tempdir().unwrap();

        for preset in PromptPreset::ALL {
            let mut prompt = TerminalPromptSettings::default();
            prompt.apply_preset(*preset);
            prompt.custom_prompt_glyph = "»".to_string();
            let script = generate_zero_fork_zsh_prompt_script(&prompt);
            assert!(!script.contains("TERM_EMU_BIN"));
            assert!(!script.contains("--render-prompt"));
            assert!(script.contains("»"));

            if zsh_path.exists() {
                let path = dir.path().join(format!("preset-{preset:?}.zsh"));
                write_zero_fork_zsh_prompt_script_to(&path, &prompt).unwrap();
                let out = Command::new(zsh_path)
                    .args(["-n", path.to_str().unwrap()])
                    .output()
                    .expect("run zsh -n");
                assert!(
                    out.status.success(),
                    "zsh -n failed for preset {preset:?}: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }

        // BranchOnly mode must not even emit async git status helper
        let branch_only = TerminalPromptSettings {
            git_style: PromptGitStyle::BranchOnly,
            directory_style: PromptDirectoryStyle::LastThree,
            clock_style: PromptClockStyle::Hour12,
            separators: PromptSeparator::Words,
            frame: PromptFrame::Rounded,
            fill: PromptFill::Blocks,
            custom_prompt_glyph: "λ".to_string(),
            ..TerminalPromptSettings::default()
        };
        let branch_script = generate_zero_fork_zsh_prompt_script(&branch_only);
        assert!(!branch_script.contains("git --no-optional-locks"));
        assert!(branch_script.contains("λ"));

        // Execute generated script in zsh to verify zero-fork prompt rendering works end-to-end!
        if zsh_path.exists() {
            let path = dir.path().join("branch-only.zsh");
            write_zero_fork_zsh_prompt_script_to(&path, &branch_only).unwrap();
            let out = Command::new(zsh_path)
                .env("LANG", "en_US.UTF-8")
                .args([
                    "-c",
                    &format!(
                        "source {} && COLUMNS=90 _term_emu_build_prompt 0 1250 0 && print -r -- \"$PROMPT\"",
                        path.display()
                    ),
                ])
                .output()
                .expect("execute compiled zsh prompt");
            assert!(
                out.status.success(),
                "executing compiled prompt failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let rendered = String::from_utf8_lossy(&out.stdout);
            assert!(rendered.contains("\x1b]133;A\x07"), "missing OSC 133;A: {rendered:?}");
            assert!(rendered.contains("\x1b]133;B\x07"), "missing OSC 133;B: {rendered:?}");
            assert!(rendered.contains("λ"), "missing glyph: {rendered:?}");
            assert!(rendered.contains("1.3s") || rendered.contains("1.2s"), "missing duration: {rendered:?}");
        }
    }

    #[test]
    fn all_seven_prompt_shapes_produce_distinct_ansi_and_zsh_outputs() {
        use std::collections::HashSet;

        let ctx = sample_ctx();
        let zsh_path = Path::new("/bin/zsh");
        let dir = tempfile::tempdir().unwrap();

        for icons in [true, false] {
            let mut ansi_outputs = HashSet::new();
            let mut zsh_scripts = HashSet::new();
            let mut zsh_rendered = HashSet::new();

            for &shape in PromptShape::ALL {
                let prompt = TerminalPromptSettings {
                    fill: PromptFill::Blocks,
                    shape,
                    icons,
                    blank_line: false,
                    ..Default::default()
                };
                let ansi = render_ansi_prompt(&prompt, &ctx, false);
                let visible = strip_zsh_and_ansi(&ansi);
                let line1 = visible.lines().next().expect("line 1 present");
                assert_eq!(
                    display_width(line1),
                    ctx.cols,
                    "shape {shape:?} (icons={icons}) misaligned line 1: {line1:?}"
                );
                assert!(
                    ansi_outputs.insert(ansi),
                    "shape {shape:?} (icons={icons}) duplicated ANSI output of another shape"
                );

                let script = generate_zero_fork_zsh_prompt_script(&prompt);
                assert!(
                    zsh_scripts.insert(script),
                    "shape {shape:?} (icons={icons}) duplicated zsh script of another shape"
                );

                if zsh_path.exists() {
                    let path = dir
                        .path()
                        .join(format!("shape-{shape:?}-{icons}.zsh"));
                    write_zero_fork_zsh_prompt_script_to(&path, &prompt).unwrap();
                    let out = Command::new(zsh_path)
                        .args(["-n", path.to_str().unwrap()])
                        .output()
                        .expect("run zsh -n");
                    assert!(
                        out.status.success(),
                        "zsh -n failed for shape {shape:?} (icons={icons}): {}",
                        String::from_utf8_lossy(&out.stderr)
                    );

                    let run = Command::new(zsh_path)
                        .env("LANG", "en_US.UTF-8")
                        .args([
                            "-c",
                            &format!(
                                "source {} && COLUMNS=90 _term_emu_build_prompt 0 1250 0 && print -r -- \"$PROMPT\"",
                                zsh_single_quote(&path.display().to_string())
                            ),
                        ])
                        .output()
                        .expect("run compiled zsh shape");
                    assert!(
                        run.status.success(),
                        "zsh execution failed for shape {shape:?} (icons={icons}): {}",
                        String::from_utf8_lossy(&run.stderr)
                    );
                    let rendered = String::from_utf8_lossy(&run.stdout).into_owned();
                    assert!(
                        zsh_rendered.insert(rendered),
                        "shape {shape:?} (icons={icons}) duplicated runtime zsh $PROMPT"
                    );
                }
            }
            assert_eq!(ansi_outputs.len(), 7);
            assert_eq!(zsh_scripts.len(), 7);
            if zsh_path.exists() {
                assert_eq!(zsh_rendered.len(), 7);
            }
        }

        // Verify Fade emits shaded caps even with icons=false
        let fade_prompt = TerminalPromptSettings {
            fill: PromptFill::Blocks,
            shape: PromptShape::Fade,
            icons: false,
            blank_line: false,
            ..Default::default()
        };
        let fade_vis = strip_zsh_and_ansi(&render_ansi_prompt(&fade_prompt, &ctx, false));
        assert!(fade_vis.contains("░▒▓"));
        assert!(fade_vis.contains("▓▒░"));
    }

    #[test]
    fn blank_line_controls_leading_newline_in_render_ansi_prompt() {
        let ctx = sample_ctx();
        let with_blank = TerminalPromptSettings {
            blank_line: true,
            ..Default::default()
        };
        let without_blank = TerminalPromptSettings {
            blank_line: false,
            ..Default::default()
        };

        let out_with = render_ansi_prompt(&with_blank, &ctx, false);
        let out_without = render_ansi_prompt(&without_blank, &ctx, false);
        assert!(out_with.starts_with('\n'), "blank_line=true must prepend newline");
        assert!(!out_without.starts_with('\n'), "blank_line=false must not prepend newline");
        assert_eq!(&out_with[1..], out_without);
    }

    #[test]
    fn zsh_script_emits_zstat_live_reload_hook_and_reloads_on_change() {
        let mut p1 = TerminalPromptSettings::default();
        p1.custom_prompt_glyph = "❯".to_string();
        let script = generate_zero_fork_zsh_prompt_script(&p1);

        assert!(script.contains("zmodload -F zsh/stat b:zstat"));
        assert!(script.contains("_TERM_EMU_PROMPT_FILE"));
        assert!(script.contains("_TERM_EMU_PROMPT_MTIME"));
        assert!(script.contains("zstat -A _te_st +mtime"));
        assert!(script.contains("builtin source \"$_TERM_EMU_PROMPT_FILE\""));
        assert!(script.contains("_term_emu_maybe_reload"));

        // Verify real zsh live-reloads updated glyph on next _term_emu_precmd call!
        let zsh_path = Path::new("/bin/zsh");
        if zsh_path.exists() {
            let dir = tempfile::tempdir().unwrap();
            let script_path = dir.path().join("native-prompt.zsh");
            write_zero_fork_zsh_prompt_script_to(&script_path, &p1).unwrap();

            let mut p2 = p1.clone();
            p2.custom_prompt_glyph = "λ".to_string();
            let script_p2 = generate_zero_fork_zsh_prompt_script(&p2);
            let next_path = dir.path().join("native-prompt-next.zsh");
            std::fs::write(&next_path, &script_p2).unwrap();

            let cmd = format!(
                "source {} && _term_emu_precmd && before=\"$PROMPT\" && mv {} {} && _term_emu_precmd && after=\"$PROMPT\" && print -r -- \"BEFORE:$before\" && print -r -- \"AFTER:$after\"",
                zsh_single_quote(&script_path.display().to_string()),
                zsh_single_quote(&next_path.display().to_string()),
                zsh_single_quote(&script_path.display().to_string()),
            );
            let out = Command::new(zsh_path)
                .env("LANG", "en_US.UTF-8")
                .args(["-c", &cmd])
                .output()
                .expect("run live reload zsh check");
            assert!(
                out.status.success(),
                "zsh live-reload script failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            let (before, after) = stdout.split_once("AFTER:").expect("expected BEFORE/AFTER markers");
            assert!(before.contains("❯"), "expected initial glyph ❯, got: {before:?}");
            assert!(after.contains("λ"), "expected reloaded glyph λ, got: {after:?}");
        }
    }

    #[test]
    fn tern_palette_adapts_legibly_to_light_vs_dark_theme_accents() {
        let dark_accents = PromptThemeAccents {
            is_dark: true,
            bg: (17, 19, 24),
            fg: (238, 242, 248),
            accent: (59, 130, 246),
            success: (34, 197, 94),
            warning: (245, 158, 11),
            danger: (239, 68, 68),
            info: (56, 189, 248),
            muted: (139, 148, 158),
        };
        let light_accents = PromptThemeAccents {
            is_dark: false,
            bg: (250, 250, 252),
            fg: (24, 24, 27),
            accent: (37, 99, 235),
            success: (22, 163, 74),
            warning: (217, 119, 6),
            danger: (220, 38, 38),
            info: (2, 132, 199),
            muted: (100, 116, 139),
        };

        let dark_pal = prompt_scheme_palette(PromptColorScheme::Tern, Some(dark_accents));
        let light_pal = prompt_scheme_palette(PromptColorScheme::Tern, Some(light_accents));

        assert_ne!(dark_pal.dir_bg, light_pal.dir_bg);
        assert_ne!(dark_pal.os_fg, light_pal.os_fg);
        assert_ne!(dark_pal.leader_fg, light_pal.leader_fg);
        assert_ne!(dark_pal.lang_bg, light_pal.lang_bg);

        // Light mode segment chips & foregrounds must maintain strong WCAG contrast.
        assert!(
            contrast_ratio(light_pal.dir_bg, light_pal.dir_fg) >= 4.5,
            "light dir contrast too low: {:?}",
            light_pal
        );
        assert!(
            contrast_ratio(light_pal.git_bg, light_pal.git_fg) >= 4.5,
            "light git contrast too low: {:?}",
            light_pal
        );
        assert!(
            contrast_ratio(light_pal.dur_bg, light_pal.dur_fg) >= 4.5,
            "light dur contrast too low: {:?}",
            light_pal
        );
        assert!(
            contrast_ratio(light_pal.lang_bg, light_pal.lang_fg) >= 4.5,
            "light lang contrast too low: {:?}",
            light_pal
        );
        assert!(
            contrast_ratio(light_accents.bg, light_pal.os_fg) >= 4.5,
            "light os_fg must be legible on light canvas: {:?}",
            light_pal.os_fg
        );
        assert!(
            relative_luminance(light_pal.dir_bg) > relative_luminance(dark_pal.dir_bg),
            "light mode dir chip should be lighter than dark mode dir chip"
        );
    }
}
