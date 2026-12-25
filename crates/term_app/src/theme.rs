use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use gpui::{BoxShadow, Global, Hsla, Pixels, Rgba, SharedString, rgba};
use m3_color::{
    Color as M3Color, ColorRole,
    dynamic::SeedScheme,
    themes::{Contrast as M3Contrast, ThemeId as M3ThemeId, ThemeMode as M3ThemeMode},
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use term_core::{
    AccentPreset, AppSettings, AppearanceMode, ColorAdjustments, ContrastLevel, DEFAULT_APP_ZOOM,
    DEFAULT_CHROME_CONTRAST, MAX_APP_ZOOM, MAX_CHROME_CONTRAST, MIN_APP_ZOOM, MIN_CHROME_CONTRAST,
    UiDensity, WindowMaterial,
};

/// Bundled Bezel UI sans-serif face registered via `bezel::ui::init`.
pub const UI_FONT_SANS: &str = "Geist";
/// Bundled Bezel UI monospace face registered via `bezel::ui::init`.
pub const UI_FONT_MONO: &str = "Geist Mono";

static BEZEL_FONTS_REGISTERED: AtomicBool = AtomicBool::new(false);
static APP_ZOOM_BITS: AtomicU32 = AtomicU32::new(DEFAULT_APP_ZOOM.to_bits());

/// Returns the active full-app UI zoom factor (`0.70`..=`1.75`, default `1.0`).
#[inline]
pub fn app_zoom() -> f32 {
    let raw = f32::from_bits(APP_ZOOM_BITS.load(Ordering::Relaxed));
    if raw.is_finite() {
        raw.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM)
    } else {
        DEFAULT_APP_ZOOM
    }
}

/// Updates the global full-app zoom multiplier read by [`px`] and UI chrome helpers.
#[inline]
pub fn set_app_zoom_atomic(zoom: f32) {
    let clamped = if zoom.is_finite() {
        (zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM) * 100.0).round() / 100.0
    } else {
        DEFAULT_APP_ZOOM
    };
    APP_ZOOM_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Zoom-aware logical pixel constructor for declarative UI layout, typography, spacing, and icons.
///
/// Mirrors `gpui::px` multiplied by the current [`app_zoom`] factor so the entire application
/// scales crisply at full Retina vector resolution. Coordinate-sensitive canvas/OS code uses
/// `gpui::px` directly.
#[inline]
pub fn px(value: f32) -> Pixels {
    gpui::px(value * app_zoom())
}

const BASE_RHYTHM_UNIT_PX: f32 = 4.0;
const BASE_CODE_FONT_PX: f32 = 13.0;
const CODE_LINE_HEIGHT_RATIO: f32 = 1.5;
const BASE_PROSE_FONT_PX: f32 = 14.0;
const PROSE_LINE_HEIGHT_RATIO: f32 = 1.65;
const BASE_COMPACT_ROW_PX: f32 = 28.0;

#[inline]
fn clamp_zoom_factor(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM)
    } else {
        DEFAULT_APP_ZOOM
    }
}

#[inline]
fn snap_to_rhythm_multiple(raw_px: f32, unit: f32) -> f32 {
    if !unit.is_finite() || unit <= 0.0 {
        return raw_px;
    }
    (raw_px / unit).round().max(1.0) * unit
}

/// Pure zoom-parameterized vertical baseline grid unit (`4.0 * zoom`).
#[inline]
pub fn rhythm_unit_for_zoom(zoom: f32) -> f32 {
    BASE_RHYTHM_UNIT_PX * clamp_zoom_factor(zoom)
}

/// Base typographic vertical rhythm unit (`4.0px` scaled cleanly by [`app_zoom`]).
#[inline]
pub fn rhythm_unit() -> f32 {
    rhythm_unit_for_zoom(app_zoom())
}

/// Pure zoom-parameterized crisp 1.5x snapped baseline line height for code & diff views.
#[inline]
pub fn code_line_height_for_zoom(zoom: f32) -> Pixels {
    let z = clamp_zoom_factor(zoom);
    let unit = rhythm_unit_for_zoom(z);
    gpui::px(snap_to_rhythm_multiple(
        BASE_CODE_FONT_PX * CODE_LINE_HEIGHT_RATIO * z,
        unit,
    ))
}

/// Crisp 1.5x snapped baseline multiple for code/diff editors (`rhythm-gpui` pattern).
#[inline]
pub fn code_line_height() -> Pixels {
    code_line_height_for_zoom(app_zoom())
}

/// Pure zoom-parameterized comfortable 1.65x snapped baseline line height for Markdown & prose.
#[inline]
pub fn prose_line_height_for_zoom(zoom: f32) -> Pixels {
    let z = clamp_zoom_factor(zoom);
    let unit = rhythm_unit_for_zoom(z);
    gpui::px(snap_to_rhythm_multiple(
        BASE_PROSE_FONT_PX * PROSE_LINE_HEIGHT_RATIO * z,
        unit,
    ))
}

/// Comfortable 1.65x snapped baseline multiple for Markdown/docs (`rhythm-gpui` pattern).
#[inline]
pub fn prose_line_height() -> Pixels {
    prose_line_height_for_zoom(app_zoom())
}

/// Pure zoom-parameterized consistent 28px scaled row height for tables/trees.
#[inline]
pub fn compact_row_height_for_zoom(zoom: f32) -> Pixels {
    let z = clamp_zoom_factor(zoom);
    let unit = rhythm_unit_for_zoom(z);
    gpui::px(snap_to_rhythm_multiple(BASE_COMPACT_ROW_PX * z, unit))
}

/// Consistent 28px scaled row height for tables, trees, and structured inspectors.
#[inline]
pub fn compact_row_height() -> Pixels {
    compact_row_height_for_zoom(app_zoom())
}

/// Records whether bundled Bezel fonts (`Geist` / `Geist Mono`) registered cleanly at startup.
pub fn set_bezel_fonts_registered(registered: bool) {
    BEZEL_FONTS_REGISTERED.store(registered, Ordering::Relaxed);
}

/// Returns whether bundled Bezel fonts (`Geist` / `Geist Mono`) registered cleanly at startup.
pub fn bezel_fonts_registered() -> bool {
    BEZEL_FONTS_REGISTERED.load(Ordering::Relaxed)
}

/// Applies bundled `"Geist"` / `"Geist Mono"` font overrides to a Bezel theme only when
/// bundled font registration succeeded; otherwise preserves `Theme::for_appearance` defaults.
pub fn apply_bezel_font_overrides(
    bt: &mut bezel::theme::Theme,
    bundled_fonts_registered: bool,
) {
    if bundled_fonts_registered {
        bt.font_sans = SharedString::from(UI_FONT_SANS);
        bt.font_body = SharedString::from(UI_FONT_SANS);
        bt.font_mono = SharedString::from(UI_FONT_MONO);
    }
}

/// Curated Material 3 Expressive reference themes (from `gpui-kit-material-color`).
#[derive(Debug, Clone, Copy)]
pub struct M3ThemeMeta {
    pub slug: &'static str,
    pub name: &'static str,
    pub id: M3ThemeId,
}

pub const M3_THEMES: &[M3ThemeMeta] = &[
    M3ThemeMeta { slug: "baseline", name: "Baseline", id: M3ThemeId::Baseline },
    M3ThemeMeta { slug: "expressive", name: "Expressive", id: M3ThemeId::Expressive },
    M3ThemeMeta { slug: "ocean", name: "Ocean", id: M3ThemeId::Ocean },
    M3ThemeMeta { slug: "forest", name: "Forest", id: M3ThemeId::Forest },
    M3ThemeMeta { slug: "sunset", name: "Sunset", id: M3ThemeId::Sunset },
    M3ThemeMeta { slug: "vibrant", name: "Vibrant", id: M3ThemeId::Vibrant },
    M3ThemeMeta { slug: "autumn", name: "Autumn", id: M3ThemeId::Autumn },
    M3ThemeMeta { slug: "sageivory", name: "Sage Ivory", id: M3ThemeId::Sageivory },
    M3ThemeMeta { slug: "tealcaramel", name: "Teal Caramel", id: M3ThemeId::Tealcaramel },
    M3ThemeMeta { slug: "spring", name: "Spring", id: M3ThemeId::Spring },
    M3ThemeMeta { slug: "neutral", name: "Neutral", id: M3ThemeId::Neutral },
    M3ThemeMeta { slug: "monochrome", name: "Mono", id: M3ThemeId::Monochrome },
];

pub fn m3_theme_id_by_slug(slug: &str) -> M3ThemeId {
    M3_THEMES
        .iter()
        .find(|t| t.slug == slug)
        .map(|t| t.id)
        .unwrap_or(M3ThemeId::Baseline)
}

pub fn m3_color_to_hsla(c: M3Color) -> Hsla {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

#[allow(dead_code)]
pub fn m3_color_with_alpha(c: M3Color, alpha: f32) -> Hsla {
    m3_color_to_hsla(c.alpha(alpha))
}

/// Curated color theme pack pairing synchronized macOS frosted-glass chrome with a full 16-color ANSI palette.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct ColorThemePack {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub window_bg_rgb: u32,
    pub pane_bg_rgb: u32,
    pub popover_bg_rgb: u32,
    pub scrim_rgb: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub default_accent: u32,
    pub accent_fg: u32,
    pub cursor_rgb: u32,
    pub selection_rgb: u32,
    pub status_working: u32,
    pub status_attention: u32,
    pub status_exited: u32,
    pub term_fg: u32,
    pub ansi: [u32; 16],
}

pub const BUILTIN_THEMES: &[ColorThemePack] = &[
    ColorThemePack {
        id: "tokyo-night-glass",
        name: "Tokyo Night Glass",
        subtitle: "Cool indigo glass & lavender glow",
        window_bg_rgb: 0x0c0f16,
        pane_bg_rgb: 0x0a0c13,
        popover_bg_rgb: 0x161923,
        scrim_rgb: 0x06080d,
        text_primary: 0xf0f3fa,
        text_secondary: 0xb4bccf,
        text_muted: 0x737b92,
        default_accent: 0xa78bfa,
        accent_fg: 0x0c0e14,
        cursor_rgb: 0xc4b5fd,
        selection_rgb: 0x818cf8,
        status_working: 0x60a5fa,
        status_attention: 0xfbbf24,
        status_exited: 0xf87171,
        term_fg: 0xe4e8f2,
        ansi: [
            0x1e222d, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            0x565f89, 0xff899d, 0xb9f27c, 0xffc777, 0x8db0ff, 0xd0b2ff, 0xa4e4ff, 0xf3f6ff,
        ],
    },
    ColorThemePack {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        subtitle: "Soothing pastel dark espresso",
        window_bg_rgb: 0x181825,
        pane_bg_rgb: 0x1e1e2e,
        popover_bg_rgb: 0x242436,
        scrim_rgb: 0x11111b,
        text_primary: 0xcdd6f4,
        text_secondary: 0xa6adc8,
        text_muted: 0x6c7086,
        default_accent: 0xcba6f7,
        accent_fg: 0x11111b,
        cursor_rgb: 0xf5e0dc,
        selection_rgb: 0xcba6f7,
        status_working: 0x89b4fa,
        status_attention: 0xf9e2af,
        status_exited: 0xf38ba8,
        term_fg: 0xcdd6f4,
        ansi: [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ],
    },
    ColorThemePack {
        id: "rose-pine",
        name: "Rosé Pine",
        subtitle: "Soho dusk with soft iris & gold",
        window_bg_rgb: 0x161422,
        pane_bg_rgb: 0x191724,
        popover_bg_rgb: 0x211e30,
        scrim_rgb: 0x100e19,
        text_primary: 0xe0def4,
        text_secondary: 0x908caa,
        text_muted: 0x6e6a86,
        default_accent: 0xc4a7e7,
        accent_fg: 0x191724,
        cursor_rgb: 0xebbcba,
        selection_rgb: 0xc4a7e7,
        status_working: 0x9ccfd8,
        status_attention: 0xf6c177,
        status_exited: 0xeb6f92,
        term_fg: 0xe0def4,
        ansi: [
            0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
        ],
    },
    ColorThemePack {
        id: "nord-frost",
        name: "Nord Frost",
        subtitle: "Arctic slate with icy cyan frost",
        window_bg_rgb: 0x242933,
        pane_bg_rgb: 0x2e3440,
        popover_bg_rgb: 0x343b49,
        scrim_rgb: 0x1a1e26,
        text_primary: 0xeceff4,
        text_secondary: 0xd8dee9,
        text_muted: 0x8190a8,
        default_accent: 0x88c0d0,
        accent_fg: 0x1e232c,
        cursor_rgb: 0x88c0d0,
        selection_rgb: 0x81a1c1,
        status_working: 0x81a1c1,
        status_attention: 0xebcb8b,
        status_exited: 0xbf616a,
        term_fg: 0xd8dee9,
        ansi: [
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
            0x4c566a, 0xd06f79, 0xb1d196, 0xf0d399, 0x88c0d0, 0xc895bf, 0x8fbcbb, 0xeceff4,
        ],
    },
    ColorThemePack {
        id: "dracula-glass",
        name: "Dracula Glass",
        subtitle: "High-contrast twilight & neon violet",
        window_bg_rgb: 0x1e1f2b,
        pane_bg_rgb: 0x282a36,
        popover_bg_rgb: 0x2f3241,
        scrim_rgb: 0x14151e,
        text_primary: 0xf8f8f2,
        text_secondary: 0xc2c6db,
        text_muted: 0x7a85b3,
        default_accent: 0xbd93f9,
        accent_fg: 0x1e1f2b,
        cursor_rgb: 0xff79c6,
        selection_rgb: 0xbd93f9,
        status_working: 0x8be9fd,
        status_attention: 0xf1fa8c,
        status_exited: 0xff5555,
        term_fg: 0xf8f8f2,
        ansi: [
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ],
    },
    ColorThemePack {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        subtitle: "Warm retro charcoal & amber",
        window_bg_rgb: 0x1d2021,
        pane_bg_rgb: 0x282828,
        popover_bg_rgb: 0x32302f,
        scrim_rgb: 0x141617,
        text_primary: 0xfbf1c7,
        text_secondary: 0xd5c4a1,
        text_muted: 0x928374,
        default_accent: 0xfe8019,
        accent_fg: 0x1d2021,
        cursor_rgb: 0xfabd2f,
        selection_rgb: 0xfe8019,
        status_working: 0x83a598,
        status_attention: 0xfabd2f,
        status_exited: 0xfb4934,
        term_fg: 0xebdbb2,
        ansi: [
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
            0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
        ],
    },
    ColorThemePack {
        id: "solarized-osaka",
        name: "Solarized Osaka",
        subtitle: "Deep ocean teal & precision contrast",
        window_bg_rgb: 0x001b22,
        pane_bg_rgb: 0x002b36,
        popover_bg_rgb: 0x073642,
        scrim_rgb: 0x001217,
        text_primary: 0xfdf6e3,
        text_secondary: 0x93a1a1,
        text_muted: 0x657b83,
        default_accent: 0x2aa198,
        accent_fg: 0x001b22,
        cursor_rgb: 0x2aa198,
        selection_rgb: 0x268bd2,
        status_working: 0x268bd2,
        status_attention: 0xb58900,
        status_exited: 0xdc322f,
        term_fg: 0x93a1a1,
        ansi: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x586e75, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    ColorThemePack {
        id: "mono-obsidian",
        name: "Mono Obsidian",
        subtitle: "Pure graphite & crisp silver chrome",
        window_bg_rgb: 0x09090b,
        pane_bg_rgb: 0x0e0e11,
        popover_bg_rgb: 0x16161b,
        scrim_rgb: 0x050507,
        text_primary: 0xf4f4f5,
        text_secondary: 0xa1a1aa,
        text_muted: 0x71717a,
        default_accent: 0xe4e4e7,
        accent_fg: 0x09090b,
        cursor_rgb: 0xfafafa,
        selection_rgb: 0xa1a1aa,
        status_working: 0x60a5fa,
        status_attention: 0xfacc15,
        status_exited: 0xf87171,
        term_fg: 0xe4e4e7,
        ansi: [
            0x18181b, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xd4d4d8,
            0x52525b, 0xfca5a5, 0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xfafafa,
        ],
    },
];

pub fn theme_pack_by_id(id: &str) -> &'static ColorThemePack {
    BUILTIN_THEMES
        .iter()
        .find(|pack| pack.id == id)
        .unwrap_or(&BUILTIN_THEMES[0])
}

/// Overarching theme preset that synchronizes the whole application chrome/surface tint,
/// accent color, terminal ANSI color scheme, and Emu agent surface theme together in one click.
#[derive(Debug, Clone, Copy)]
pub struct UnifiedThemeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub appearance_mode: AppearanceMode,
    pub m3_theme: &'static str,
    pub seed_hex: Option<&'static str>,
    pub accent_preset: AccentPreset,
    pub terminal_theme_id: &'static str,
    pub agent_theme: &'static str,
    pub chrome_preview_rgb: u32,
    pub surface_preview_rgb: u32,
    pub accent_preview_rgb: u32,
}

pub const UNIFIED_THEMES: &[UnifiedThemeSpec] = &[
    UnifiedThemeSpec {
        id: "tokyo-night",
        name: "Tokyo Night",
        subtitle: "Cool indigo chrome & lavender terminal",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "ocean",
        seed_hex: Some("#7aa2f7"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "tokyo-night-glass",
        agent_theme: "tokyo-night",
        chrome_preview_rgb: 0x0c0f16,
        surface_preview_rgb: 0x161923,
        accent_preview_rgb: 0x7aa2f7,
    },
    UnifiedThemeSpec {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        subtitle: "Pastel espresso app & mocha terminal",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "expressive",
        seed_hex: Some("#cba6f7"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "catppuccin-mocha",
        agent_theme: "catppuccin-mocha",
        chrome_preview_rgb: 0x181825,
        surface_preview_rgb: 0x242436,
        accent_preview_rgb: 0xcba6f7,
    },
    UnifiedThemeSpec {
        id: "rose-pine",
        name: "Rosé Pine",
        subtitle: "Dusk iris chrome & soft gold terminal",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "expressive",
        seed_hex: Some("#c4a7e7"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "rose-pine",
        agent_theme: "rose-pine",
        chrome_preview_rgb: 0x161422,
        surface_preview_rgb: 0x211e30,
        accent_preview_rgb: 0xebbcba,
    },
    UnifiedThemeSpec {
        id: "nord-frost",
        name: "Nord Frost",
        subtitle: "Arctic slate chrome & icy cyan terminal",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "ocean",
        seed_hex: Some("#88c0d0"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "nord-frost",
        agent_theme: "nord",
        chrome_preview_rgb: 0x242933,
        surface_preview_rgb: 0x2e3440,
        accent_preview_rgb: 0x88c0d0,
    },
    UnifiedThemeSpec {
        id: "dracula",
        name: "Dracula",
        subtitle: "Twilight charcoal & neon violet",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "vibrant",
        seed_hex: Some("#bd93f9"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "dracula-glass",
        agent_theme: "dracula",
        chrome_preview_rgb: 0x1e1f2b,
        surface_preview_rgb: 0x282a36,
        accent_preview_rgb: 0xbd93f9,
    },
    UnifiedThemeSpec {
        id: "gruvbox-warm",
        name: "Gruvbox Warm",
        subtitle: "Retro charcoal chrome & warm amber",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "autumn",
        seed_hex: Some("#fe8019"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "gruvbox-dark",
        agent_theme: "gruvbox-dark",
        chrome_preview_rgb: 0x1d2021,
        surface_preview_rgb: 0x282828,
        accent_preview_rgb: 0xfe8019,
    },
    UnifiedThemeSpec {
        id: "solarized-ocean",
        name: "Solarized Ocean",
        subtitle: "Deep ocean teal & precision contrast",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "tealcaramel",
        seed_hex: Some("#2aa198"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "solarized-osaka",
        agent_theme: "solarized-dark",
        chrome_preview_rgb: 0x001b22,
        surface_preview_rgb: 0x002b36,
        accent_preview_rgb: 0x2aa198,
    },
    UnifiedThemeSpec {
        id: "mono-obsidian",
        name: "Mono Obsidian",
        subtitle: "Achromatic graphite chrome & crisp silver",
        appearance_mode: AppearanceMode::Dark,
        m3_theme: "monochrome",
        seed_hex: None,
        accent_preset: AccentPreset::Mono,
        terminal_theme_id: "mono-obsidian",
        agent_theme: "dark",
        chrome_preview_rgb: 0x09090b,
        surface_preview_rgb: 0x141418,
        accent_preview_rgb: 0xe4e4e7,
    },
    UnifiedThemeSpec {
        id: "studio-light",
        name: "Studio Light",
        subtitle: "Crisp neutral paper & ink chrome",
        appearance_mode: AppearanceMode::Light,
        m3_theme: "monochrome",
        seed_hex: None,
        accent_preset: AccentPreset::Mono,
        terminal_theme_id: "mono-obsidian",
        agent_theme: "light",
        chrome_preview_rgb: 0xf4f4f5,
        surface_preview_rgb: 0xffffff,
        accent_preview_rgb: 0x18181b,
    },
    UnifiedThemeSpec {
        id: "sage-daylight",
        name: "Sage Daylight",
        subtitle: "Botanical sage light chrome & nord terminal",
        appearance_mode: AppearanceMode::Light,
        m3_theme: "sageivory",
        seed_hex: Some("#4a7c59"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "nord-frost",
        agent_theme: "light",
        chrome_preview_rgb: 0xf0f4f1,
        surface_preview_rgb: 0xfbfdfb,
        accent_preview_rgb: 0x4a7c59,
    },
    UnifiedThemeSpec {
        id: "ocean-daylight",
        name: "Ocean Daylight",
        subtitle: "Coastal sky light chrome & crisp slate",
        appearance_mode: AppearanceMode::Light,
        m3_theme: "ocean",
        seed_hex: Some("#0284c7"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "tokyo-night-glass",
        agent_theme: "light",
        chrome_preview_rgb: 0xf0f6fa,
        surface_preview_rgb: 0xfbfdff,
        accent_preview_rgb: 0x0284c7,
    },
    UnifiedThemeSpec {
        id: "warm-paper",
        name: "Warm Paper",
        subtitle: "Editorial sand chrome & warm amber accent",
        appearance_mode: AppearanceMode::Light,
        m3_theme: "autumn",
        seed_hex: Some("#c27803"),
        accent_preset: AccentPreset::ThemeDefault,
        terminal_theme_id: "gruvbox-dark",
        agent_theme: "light",
        chrome_preview_rgb: 0xf7f2ea,
        surface_preview_rgb: 0xfffcf7,
        accent_preview_rgb: 0xc27803,
    },
];

/// Applies an overarching theme across the whole app, terminal ANSI scheme, and Emu surface.
pub fn apply_unified_theme(settings: &mut AppSettings, spec: &UnifiedThemeSpec) {
    settings.appearance_mode = spec.appearance_mode;
    settings.m3_theme = spec.m3_theme.to_string();
    settings.m3_seed_hex = spec.seed_hex.map(str::to_string);
    settings.accent_preset = spec.accent_preset;
    settings.theme_id = spec.terminal_theme_id.to_string();
    match spec.appearance_mode {
        AppearanceMode::Dark => {
            settings.agent_config.pi.appearance.dark_theme = spec.agent_theme.to_string();
        }
        AppearanceMode::Light => {
            settings.agent_config.pi.appearance.light_theme = spec.agent_theme.to_string();
        }
    }
    settings
        .agent_surface
        .apply_from_pi_appearance(&settings.agent_config.pi.appearance);
}

/// Returns the matching overarching theme ID when `settings` aligns with a preset in
/// [`UNIFIED_THEMES`], or `None` when the user has customized app & terminal themes independently.
pub fn active_unified_theme_id(settings: &AppSettings) -> Option<&'static str> {
    UNIFIED_THEMES
        .iter()
        .find(|spec| {
            settings.appearance_mode == spec.appearance_mode
                && settings.theme_id == spec.terminal_theme_id
                && settings.accent_preset == spec.accent_preset
                && settings.m3_theme.eq_ignore_ascii_case(spec.m3_theme)
                && match (settings.m3_seed_hex.as_deref(), spec.seed_hex) {
                    (Some(a), Some(b)) => a.trim().eq_ignore_ascii_case(b),
                    (None, None) => true,
                    _ => false,
                }
        })
        .map(|spec| spec.id)
}

#[derive(Debug, Clone, Copy)]
pub struct AccentPresetSpec {
    pub preset: AccentPreset,
    pub label: &'static str,
    pub rgb: Option<(u32, u32)>,
}

pub const ACCENT_PRESETS: &[AccentPresetSpec] = &[
    AccentPresetSpec { preset: AccentPreset::ThemeDefault, label: "Theme", rgb: None },
    AccentPresetSpec { preset: AccentPreset::Lavender, label: "Lavender", rgb: Some((0xa78bfa, 0x0c0e14)) },
    AccentPresetSpec { preset: AccentPreset::Sky, label: "Sky", rgb: Some((0x38bdf8, 0x08131a)) },
    AccentPresetSpec { preset: AccentPreset::Emerald, label: "Emerald", rgb: Some((0x34d399, 0x061610)) },
    AccentPresetSpec { preset: AccentPreset::Amber, label: "Amber", rgb: Some((0xfbbf24, 0x1a1304)) },
    AccentPresetSpec { preset: AccentPreset::Rose, label: "Rose", rgb: Some((0xfb7185, 0x1c080c)) },
    AccentPresetSpec { preset: AccentPreset::Coral, label: "Coral", rgb: Some((0xf97316, 0x1a0d05)) },
    AccentPresetSpec { preset: AccentPreset::Cyan, label: "Cyan", rgb: Some((0x22d3ee, 0x061519)) },
    AccentPresetSpec { preset: AccentPreset::Mono, label: "Mono", rgb: Some((0xe4e4e7, 0x09090b)) },
];

#[allow(dead_code)]
pub fn accent_preset_rgb(preset: AccentPreset) -> Option<(u32, u32)> {
    ACCENT_PRESETS
        .iter()
        .find(|spec| spec.preset == preset)
        .and_then(|spec| spec.rgb)
}

/// Application-wide settings + precomputed theme tokens stored as a GPUI `Global`.
#[derive(Debug, Clone)]
pub struct AppThemeState {
    pub settings: AppSettings,
    pub theme: ThemeTokens,
}

impl Global for AppThemeState {}

impl AppThemeState {
    pub fn new(mut settings: AppSettings) -> Self {
        settings.clamp();
        let theme = ThemeTokens::from_settings(&settings);
        Self { settings, theme }
    }

    pub fn update(&mut self, mutate: impl FnOnce(&mut AppSettings)) {
        mutate(&mut self.settings);
        self.settings.clamp();
        self.theme = ThemeTokens::from_settings(&self.settings);
    }

    pub fn reset_defaults(&mut self) {
        self.settings = AppSettings::default();
        self.theme = ThemeTokens::from_settings(&self.settings);
    }
}

pub fn bezel_appearance(mode: AppearanceMode) -> bezel::theme::Appearance {
    match mode {
        AppearanceMode::Dark => bezel::theme::Appearance::Dark,
        AppearanceMode::Light => bezel::theme::Appearance::Light,
    }
}

pub fn bezel_appearance_mode(mode: AppearanceMode) -> bezel::theme::appearance::AppearanceMode {
    match mode {
        AppearanceMode::Dark => bezel::theme::appearance::AppearanceMode::Dark,
        AppearanceMode::Light => bezel::theme::appearance::AppearanceMode::Light,
    }
}

fn srgb_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_to_oklch_tint(r: f32, g: f32, b: f32) -> bezel::theme::Tint {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);

    let l = (0.412_221_47 * lr + 0.536_332_55 * lg + 0.051_445_995 * lb).cbrt();
    let m = (0.211_903_5 * lr + 0.680_699_5 * lg + 0.107_396_96 * lb).cbrt();
    let s = (0.088_302_46 * lr + 0.281_718_85 * lg + 0.629_978_7 * lb).cbrt();

    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b_ok = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let chroma = a.hypot(b_ok);
    if chroma < 0.015 {
        return bezel::theme::Tint::NONE;
    }
    let hue = b_ok.atan2(a).to_degrees().rem_euclid(360.0);
    bezel::theme::Tint::new(hue, chroma.clamp(0.10, 0.17))
}

fn rgb_u32_to_oklch_tint(rgb: u32) -> bezel::theme::Tint {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    srgb_to_oklch_tint(r, g, b)
}

pub fn bezel_brand_from_settings(settings: &AppSettings) -> bezel::theme::Brand {
    use bezel::theme::{Brand, Ink, Tint, Vibrancy};

    // Derive the Material 3 theme's OKLCH hue & chroma from custom seed hex or selected M3 theme.
    // Only explicit achromatic slugs ("neutral" / "monochrome") stay untinted.
    let theme_tint: Tint = if let Some(seed_rgb) = settings
        .m3_seed_hex
        .as_deref()
        .and_then(SeedScheme::parse_hex)
    {
        rgb_u32_to_oklch_tint(seed_rgb)
    } else if !matches!(settings.m3_theme.as_str(), "neutral" | "monochrome" | "") {
        let primary = m3_theme_id_by_slug(&settings.m3_theme)
            .scheme(M3ThemeMode::Dark, M3Contrast::Standard)
            .get(ColorRole::PRIMARY);
        srgb_to_oklch_tint(primary.r, primary.g, primary.b)
    } else {
        Tint::NONE
    };

    let accent = match settings.accent_preset {
        AccentPreset::Mono => Tint::NONE,
        AccentPreset::Lavender => Tint::new(290.0, 0.14),
        AccentPreset::Sky => Tint::new(230.0, 0.14),
        AccentPreset::Emerald => Tint::new(160.0, 0.13),
        AccentPreset::Amber => Tint::new(82.0, 0.15),
        AccentPreset::Rose => Tint::new(12.0, 0.16),
        AccentPreset::Coral => Tint::new(42.0, 0.16),
        AccentPreset::Cyan => Tint::new(205.0, 0.13),
        AccentPreset::ThemeDefault => theme_tint,
    };

    // Apply a balanced OKLCH surface tint (0.044 for M3/seed themes, 0.026 subtle wash for
    // explicit chromatic accent presets in neutral mode; Mono stays pure achromatic).
    let surface_tint = if matches!(settings.accent_preset, AccentPreset::Mono) {
        Tint::NONE
    } else if theme_tint.chroma > 0.0 {
        Tint::new(theme_tint.hue, 0.044)
    } else if accent.chroma > 0.0 {
        Tint::new(accent.hue, 0.026)
    } else {
        Tint::NONE
    };

    let ink = match settings.m3_contrast {
        ContrastLevel::Standard => Ink::APPKIT,
        ContrastLevel::Medium | ContrastLevel::High => Ink::ACCESSIBLE,
    };

    let vibrancy = match settings.window_material {
        WindowMaterial::Solid => Vibrancy::Off,
        WindowMaterial::LiquidGlass | WindowMaterial::Clear => {
            if settings.window_opacity >= 0.99 {
                Vibrancy::Off
            } else {
                Vibrancy::Auto
            }
        }
    };

    Brand {
        tint: surface_tint,
        accent,
        vibrancy,
        ink,
        ..Brand::default()
    }
}

/// Applies real-time Brightness, Contrast, Gamma, Saturation, Vibrance, and Warmth
/// adjustments to a single [`Hsla`] color while preserving alpha.
pub fn adjust_hsla(color: Hsla, adj: &ColorAdjustments) -> Hsla {
    if adj.is_default() || color.a <= 0.001 {
        return color;
    }
    let rgba: Rgba = color.into();
    let mut r = rgba.r.clamp(0.0, 1.0);
    let mut g = rgba.g.clamp(0.0, 1.0);
    let mut b = rgba.b.clamp(0.0, 1.0);

    // 1. Gamma curve
    if (adj.gamma - 1.0).abs() > 0.005 {
        let inv_gamma = 1.0 / adj.gamma.clamp(0.70, 1.40);
        r = r.powf(inv_gamma);
        g = g.powf(inv_gamma);
        b = b.powf(inv_gamma);
    }

    // 2. Contrast around midpoint 0.5 + brightness shift
    let contrast_mult = (1.0 + adj.contrast).clamp(0.5, 1.8);
    let bright = adj.brightness * 0.55;
    r = ((r - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    g = ((g - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    b = ((b - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);

    // 3. Warmth (cooler blue <-> warmer amber)
    if adj.warmth.abs() > 0.001 {
        let w = adj.warmth * 0.22;
        r = (r + w).clamp(0.0, 1.0);
        g = (g + w * 0.25).clamp(0.0, 1.0);
        b = (b - w).clamp(0.0, 1.0);
    }

    // 4. Saturation & Vibrance (smart boost for lower-chroma colors)
    if adj.saturation.abs() > 0.001 || adj.vibrance.abs() > 0.001 {
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let chroma = max_c - min_c;
        let sat_factor = (1.0 + adj.saturation + adj.vibrance * (1.0 - chroma)).clamp(0.0, 2.2);
        r = (luma + (r - luma) * sat_factor).clamp(0.0, 1.0);
        g = (luma + (g - luma) * sat_factor).clamp(0.0, 1.0);
        b = (luma + (b - luma) * sat_factor).clamp(0.0, 1.0);
    }

    let mut out: Hsla = Rgba {
        r,
        g,
        b,
        a: rgba.a,
    }
    .into();
    out.a = color.a;
    out
}

/// Applies [`ColorAdjustments`] across surfaces, inks, accents, semantic roles, and ANSI colors.
pub fn apply_color_adjustments(bt: &mut bezel::theme::Theme, adj: &ColorAdjustments) {
    if adj.is_default() {
        return;
    }
    let f = |c: &mut Hsla| *c = adjust_hsla(*c, adj);
    f(&mut bt.bg);
    f(&mut bt.surface);
    f(&mut bt.surface_card);
    f(&mut bt.surface_overlay);
    f(&mut bt.surface_raised);
    f(&mut bt.surface_raised_hover);
    f(&mut bt.surface_dialog);
    f(&mut bt.input_bg);
    f(&mut bt.vibrancy_tone);
    f(&mut bt.terminal_bg);
    f(&mut bt.text);
    f(&mut bt.text_muted);
    f(&mut bt.text_faint);
    f(&mut bt.accent);
    f(&mut bt.solid);
    f(&mut bt.on_solid);
    f(&mut bt.on_accent);
    f(&mut bt.ring);
    f(&mut bt.success);
    f(&mut bt.warning);
    f(&mut bt.danger);
    f(&mut bt.danger_muted);
    for ansi in &mut bt.terminal_ansi {
        f(ansi);
    }
}

/// Scales chrome border, divider, and interactive hover/active alpha channels by `contrast`
/// (clamped to [`MIN_CHROME_CONTRAST`]..=[`MAX_CHROME_CONTRAST`]).
pub fn apply_chrome_contrast(bt: &mut bezel::theme::Theme, contrast: f32) {
    let contrast = if contrast.is_finite() {
        contrast.clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST)
    } else {
        DEFAULT_CHROME_CONTRAST
    };
    if (contrast - 1.0).abs() <= 0.005 {
        return;
    }
    let scale = |c: &mut Hsla| {
        c.a = (c.a * contrast).clamp(0.03, 0.95);
    };
    scale(&mut bt.border_faint);
    scale(&mut bt.border);
    scale(&mut bt.border_strong);
    scale(&mut bt.element_hover);
    scale(&mut bt.element_active);
}

/// Applies subtle editorial inline-code washes so inline code spans flow effortlessly in prose
/// instead of appearing as heavy high-contrast grey boxes.
pub fn apply_editorial_code_wash(bt: &mut bezel::theme::Theme) {
    if bt.appearance.is_dark() {
        bt.code_wash = gpui::hsla(0.0, 0.0, 1.0, 0.045);
    } else {
        bt.code_wash = gpui::hsla(0.0, 0.0, 0.0, 0.038);
    }
}

/// Builds a standalone [`bezel::theme::Theme`] matching `settings` (including bundled Geist faces).
pub fn bezel_theme_from_settings(settings: &AppSettings) -> bezel::theme::Theme {
    let brand = bezel_brand_from_settings(settings);
    let mut bt = bezel::theme::Theme::branded(&brand, bezel_appearance(settings.appearance_mode));
    apply_chrome_contrast(&mut bt, settings.chrome_contrast);
    apply_color_adjustments(&mut bt, &settings.color_adjustments);
    apply_editorial_code_wash(&mut bt);
    bt.font_sans = SharedString::from(UI_FONT_SANS);
    bt.font_body = SharedString::from(UI_FONT_SANS);
    bt.font_mono = SharedString::from(UI_FONT_MONO);
    bt
}

/// Reads the active [`bezel::theme::Theme`] from the GPUI environment (respecting local material
/// scopes via `Theme::of(cx)`), falling back safely in headless tests without Bezel initialized.
pub fn bezel_theme(cx: &gpui::App) -> bezel::theme::Theme {
    if cx.try_global::<bezel::theme::Theme>().is_some() {
        bezel::theme::Theme::of(cx).clone()
    } else if let Some(state) = cx.try_global::<AppThemeState>() {
        bezel_theme_from_settings(&state.settings)
    } else {
        let mut bt = bezel::theme::Theme::dark();
        bt.font_sans = SharedString::from(UI_FONT_SANS);
        bt.font_body = SharedString::from(UI_FONT_SANS);
        bt.font_mono = SharedString::from(UI_FONT_MONO);
        bt
    }
}

/// Resolves the UI sans-serif font family from a Bezel theme, upgrading platform aliases to
/// `"Geist"` only when bundled Bezel fonts registered cleanly.
pub fn ui_font_sans(bt: &bezel::theme::Theme) -> SharedString {
    if bezel_fonts_registered()
        && (bt.font_sans.is_empty() || bt.font_sans.as_ref() == ".SystemUIFont")
    {
        SharedString::from(UI_FONT_SANS)
    } else if bt.font_sans.is_empty() {
        SharedString::from(".SystemUIFont")
    } else {
        bt.font_sans.clone()
    }
}

/// Resolves the UI monospace font family from a Bezel theme, upgrading platform aliases to
/// `"Geist Mono"` only when bundled Bezel fonts registered cleanly.
pub fn ui_font_mono(bt: &bezel::theme::Theme) -> SharedString {
    if bezel_fonts_registered()
        && (bt.font_mono.is_empty() || bt.font_mono.as_ref() == ".AppleSystemUIFontMonospaced")
    {
        SharedString::from(UI_FONT_MONO)
    } else if bt.font_mono.is_empty() {
        SharedString::from(".AppleSystemUIFontMonospaced")
    } else {
        bt.font_mono.clone()
    }
}

/// Upgrades the installed Bezel `Theme` global from platform fallback font aliases to bundled
/// `"Geist"` / `"Geist Mono"` faces when bundled font registration succeeded.
pub fn ensure_bezel_fonts(cx: &mut gpui::App) {
    if !bezel_fonts_registered() {
        return;
    }
    if cx.has_global::<bezel::theme::Theme>() {
        let bt = cx.global_mut::<bezel::theme::Theme>();
        if bt.font_sans.is_empty() || bt.font_sans.as_ref() == ".SystemUIFont" {
            bt.font_sans = SharedString::from(UI_FONT_SANS);
        }
        if bt.font_body.is_empty() || bt.font_body.as_ref() == ".SystemUIFont" {
            bt.font_body = SharedString::from(UI_FONT_SANS);
        }
        if bt.font_mono.is_empty() || bt.font_mono.as_ref() == ".AppleSystemUIFontMonospaced" {
            bt.font_mono = SharedString::from(UI_FONT_MONO);
        }
    }
}

pub fn sync_bezel_theme(settings: &AppSettings, cx: &mut gpui::App) {
    use bezel::theme::AppExt as _;

    set_app_zoom_atomic(settings.app_zoom);
    let target_base_text = bezel::theme::TextStyle::Body.size() * app_zoom();
    if (bezel::theme::base_text_size() - target_base_text).abs() > 0.01 {
        cx.set_base_text_size(target_base_text);
    }

    let bundled_fonts = bezel_fonts_registered();
    let contrast = if settings.chrome_contrast.is_finite() {
        settings
            .chrome_contrast
            .clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST)
    } else {
        DEFAULT_CHROME_CONTRAST
    };
    let next_brand = bezel_brand_from_settings(settings);
    let palette_brand = next_brand;
    let color_adj = settings.color_adjustments;

    cx.set_palette(move |appearance| {
        let mut bt = bezel::theme::Theme::branded(&palette_brand, appearance);
        apply_chrome_contrast(&mut bt, contrast);
        apply_color_adjustments(&mut bt, &color_adj);
        apply_editorial_code_wash(&mut bt);
        apply_bezel_font_overrides(&mut bt, bundled_fonts);
        bt
    });
    cx.set_appearance_mode(bezel_appearance_mode(settings.appearance_mode));
    if cx.brand() != next_brand {
        cx.set_brand(next_brand);
    }

    let mut bt =
        bezel::theme::Theme::branded(&next_brand, bezel_appearance(settings.appearance_mode));
    apply_chrome_contrast(&mut bt, contrast);
    apply_color_adjustments(&mut bt, &color_adj);
    apply_editorial_code_wash(&mut bt);
    apply_bezel_font_overrides(&mut bt, bundled_fonts);
    bezel::theme::Theme::install_custom(bt, cx);
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ThemeTokens {
    // Material 3 Expressive Semantic Color Roles
    pub is_dark: bool,
    pub floating_cards: bool,
    pub surface: Hsla,
    pub surface_container_lowest: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub tertiary: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,
    pub success: Hsla,
    pub success_container: Hsla,
    pub warning_container: Hsla,
    pub info: Hsla,

    // Workspace & Chrome Roles (derived cleanly from M3 Scheme)
    pub window_bg: Hsla,
    pub titlebar_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub sidebar_border: Hsla,
    pub pane_bg: Hsla,
    pub pane_bg_solid: Hsla,
    pub pane_border: Hsla,
    pub pane_border_focused: Hsla,
    pub tab_active_bg: Hsla,
    pub tab_active_border: Hsla,
    pub tab_hover_bg: Hsla,
    pub input_bg: Hsla,
    pub input_border: Hsla,
    pub popover_bg: Hsla,
    pub popover_border: Hsla,
    pub modal_scrim: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub accent_fg: Hsla,
    pub status_working: Hsla,
    pub status_attention: Hsla,
    pub status_exited: Hsla,
    pub selection_bg: Hsla,
    pub search_match_bg: Hsla,
    pub search_active_bg: Hsla,
    pub cursor_color: Hsla,
    pub scrollbar_thumb: Hsla,
    pub scrollbar_thumb_hover: Hsla,

    // Terminal foreground, background & 16-color ANSI palette
    pub term_fg: Hsla,
    pub term_bg: Hsla,
    pub ansi_palette: [Hsla; 16],
    pub bold_is_bright: bool,
    pub unfocused_pane_opacity: f32,

    // Metrics
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height_multiplier: f32,
    pub pane_radius: Pixels,
    pub pane_gutter: Pixels,
    pub pane_padding: Pixels,
    pub pane_padding_y: Pixels,
    pub sidebar_row_height: Pixels,
    pub titlebar_height: Pixels,
}

impl ThemeTokens {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let pack = theme_pack_by_id(&settings.theme_id);
        let brand = bezel_brand_from_settings(settings);
        let appearance = bezel_appearance(settings.appearance_mode);
        let bt = bezel_theme_from_settings(settings);
        let is_dark = appearance.is_dark();
        let has_chromatic_accent = brand.accent.chroma > 0.0;
        let zoom = if settings.app_zoom.is_finite() {
            settings.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM)
        } else {
            DEFAULT_APP_ZOOM
        };

        let sidebar_row_height = match settings.ui_density {
            UiDensity::Compact => gpui::px(28.0 * zoom),
            UiDensity::Comfortable => gpui::px(32.0 * zoom),
            UiDensity::Spacious => gpui::px(36.0 * zoom),
        };

        // Crisp Bezel OKLCH neutral surface ladder (dark lifts from #060606; light recedes chrome
        // to #f4f4f4 while keeping content planes pure white separated by 1px hairlines).
        let (
            surface,
            surface_lowest,
            surface_low,
            surface_cont,
            surface_high,
            surface_highest,
            pane_base,
        ) = if is_dark {
            (
                bt.bg,
                bt.bg,
                bt.surface,
                bt.surface_card,
                bt.surface_overlay,
                bt.surface_raised,
                bt.surface,
            )
        } else {
            (
                bt.surface,
                bt.bg,
                bt.surface_card,
                bt.surface,
                bt.surface_raised,
                bt.surface_raised_hover,
                bt.bg,
            )
        };

        // Accent: neutral high-contrast plate by default, or OKLCH brand accent when configured.
        let accent = if has_chromatic_accent {
            bt.accent
        } else {
            bt.solid
        };
        let accent_fg = bezel::theme::legible_on(accent, bt.solid, bt.on_solid);
        let accent_hover = bezel::theme::mix_oklab(
            accent,
            if is_dark {
                gpui::white()
            } else {
                gpui::black()
            },
            0.10,
        );

        let info = bezel::theme::oklch(if is_dark { 0.74 } else { 0.52 }, 0.145, 240.0);
        let tertiary = bezel::theme::oklch(if is_dark { 0.72 } else { 0.52 }, 0.135, 205.0);

        let win_alpha = match settings.window_material {
            WindowMaterial::Solid => 1.0,
            WindowMaterial::LiquidGlass => (settings.window_opacity * 0.72).clamp(0.12, 0.92),
            WindowMaterial::Clear => settings.window_opacity.clamp(0.12, 1.0),
        };
        let pane_alpha = match settings.window_material {
            WindowMaterial::Solid => 1.0,
            WindowMaterial::LiquidGlass => (settings.pane_opacity * 0.86).clamp(0.0, 0.96),
            WindowMaterial::Clear => settings.pane_opacity.clamp(0.0, 1.0),
        };

        let ansi_palette = if is_dark {
            let mut palette = [Hsla::transparent_black(); 16];
            for (index, &hex) in pack.ansi.iter().enumerate() {
                palette[index] = adjust_hsla(rgb_alpha(hex, 0xff), &settings.color_adjustments);
            }
            palette[10] = bt.success;
            palette
        } else {
            bt.terminal_ansi
        };

        // Crisp native Bezel corner radius (default 10px = Theme::panel_radius(), bounded by
        // Theme::surface_radius() = 12px so cards never look over-rounded).
        let pane_radius = if settings.floating_cards {
            let max_r = bezel::theme::Theme::surface_radius();
            let clamped = settings.pane_radius.clamp(0.0, max_r);
            gpui::px(if (clamped - 12.0).abs() < f32::EPSILON {
                bezel::theme::Theme::panel_radius()
            } else {
                clamped
            })
        } else {
            gpui::px(0.0)
        };

        let font_family = if settings.font_family.trim().is_empty() {
            SharedString::from(UI_FONT_MONO)
        } else {
            SharedString::from(settings.font_family.clone())
        };

        let text_muted = bt.ink(if is_dark { 0.44 } else { 0.46 });
        let tint_alpha = if is_dark { 0.12 } else { 0.10 };

        Self {
            is_dark,
            floating_cards: settings.floating_cards,
            surface,
            surface_container_lowest: surface_lowest,
            surface_container_low: surface_low,
            surface_container: surface_cont,
            surface_container_high: surface_high,
            surface_container_highest: surface_highest,
            primary_container: accent.opacity(if is_dark { 0.14 } else { 0.10 }),
            on_primary_container: if has_chromatic_accent { accent } else { bt.text },
            secondary_container: bt.surface_raised,
            on_secondary_container: bt.text,
            tertiary,
            outline: bt.border_strong,
            outline_variant: bt.border,
            error_container: bt.danger.opacity(tint_alpha),
            on_error_container: bt.danger_muted,
            success: bt.success,
            success_container: bt.success.opacity(tint_alpha),
            warning_container: bt.warning.opacity(tint_alpha),
            info,

            window_bg: if settings.window_material == WindowMaterial::Solid
                || settings.window_opacity >= 0.99
            {
                bt.surface
            } else {
                bt.vibrancy_tone.opacity(win_alpha)
            },
            titlebar_bg: rgba(0x00000000).into(),
            sidebar_bg: rgba(0x00000000).into(),
            sidebar_border: bt.border_faint,
            pane_bg: pane_base.opacity(pane_alpha),
            pane_bg_solid: pane_base,
            pane_border: bt.border,
            pane_border_focused: if has_chromatic_accent {
                accent.opacity(0.65)
            } else {
                bt.border_strong
            },
            tab_active_bg: bt.element_active,
            tab_active_border: bt.border,
            tab_hover_bg: bt.element_hover,
            input_bg: bt.input_bg,
            input_border: bt.border,
            popover_bg: bt.surface_overlay,
            popover_border: bt.border,
            modal_scrim: bt.scrim(),
            text_primary: bt.text,
            text_secondary: bt.text_muted,
            text_muted,
            accent,
            accent_hover,
            accent_soft: accent.opacity(if is_dark { 0.14 } else { 0.10 }),
            accent_border: if has_chromatic_accent {
                accent.opacity(if is_dark { 0.34 } else { 0.28 })
            } else {
                bt.border_strong
            },
            accent_fg,
            status_working: info,
            status_attention: bt.warning,
            status_exited: bt.danger,
            selection_bg: bt.selection.opacity(if is_dark { 0.45 } else { 0.55 }),
            search_match_bg: bt.warning.opacity(if is_dark { 0.25 } else { 0.28 }),
            search_active_bg: bt.warning.opacity(if is_dark { 0.55 } else { 0.52 }),
            cursor_color: if has_chromatic_accent {
                accent
            } else {
                bt.cursor
            },
            scrollbar_thumb: bt.ink(if is_dark { 0.18 } else { 0.16 }),
            scrollbar_thumb_hover: bt.ink(if is_dark { 0.34 } else { 0.30 }),

            term_fg: bt.text,
            term_bg: bt.terminal_bg.opacity(pane_alpha),
            ansi_palette,
            bold_is_bright: settings.bold_is_bright,
            unfocused_pane_opacity: settings.unfocused_pane_opacity.clamp(0.45, 1.0),

            font_family,
            font_size: gpui::px((settings.font_size * zoom).clamp(7.0, 48.0)),
            line_height_multiplier: settings.line_height_multiplier,
            pane_radius: gpui::px(f32::from(pane_radius) * zoom),
            pane_gutter: gpui::px(settings.pane_margin.clamp(0.0, 28.0) * zoom),
            pane_padding: gpui::px(settings.pane_padding.clamp(0.0, 36.0) * zoom),
            pane_padding_y: gpui::px(settings.pane_padding_y.clamp(0.0, 36.0) * zoom),
            sidebar_row_height,
            titlebar_height: gpui::px(bezel::theme::Theme::TITLEBAR_HEIGHT * zoom),
        }
    }

    /// Subtle Bezel elevation shadow for popovers, command palette, modals, and floating cards.
    #[allow(dead_code)]
    pub fn elevation_shadow(&self) -> Vec<BoxShadow> {
        let mut shadows = bezel::theme::surface_shadows();
        if self.is_dark {
            shadows.extend(bezel::theme::content_shadows());
        }
        shadows
    }

    /// Resolves an `alacritty_terminal` background color to GPUI `Hsla`, returning `None`
    /// for the default terminal background so smoked pane glass shines through cleanly.
    pub fn resolve_bg(&self, color: Color, flags: Flags) -> Option<Hsla> {
        if flags.contains(Flags::INVERSE) {
            return Some(self.resolve_fg_raw(color, flags));
        }
        match color {
            Color::Named(NamedColor::Background) => None,
            other => Some(self.color_to_hsla(other)),
        }
    }

    pub fn resolve_fg(&self, fg: Color, bg: Color, flags: Flags) -> Hsla {
        let mut color = if flags.contains(Flags::INVERSE) {
            match bg {
                Color::Named(NamedColor::Background) => self.pane_bg_solid,
                other => self.color_to_hsla(other),
            }
        } else {
            self.resolve_fg_raw(fg, flags)
        };

        if flags.contains(Flags::DIM) {
            color.a *= 0.65;
        }
        if flags.contains(Flags::HIDDEN) {
            color.a = 0.0;
        }
        color
    }

    fn resolve_fg_raw(&self, color: Color, flags: Flags) -> Hsla {
        let effective = if self.bold_is_bright && flags.contains(Flags::BOLD) {
            match color {
                Color::Named(NamedColor::Black) => Color::Named(NamedColor::BrightBlack),
                Color::Named(NamedColor::Red) => Color::Named(NamedColor::BrightRed),
                Color::Named(NamedColor::Green) => Color::Named(NamedColor::BrightGreen),
                Color::Named(NamedColor::Yellow) => Color::Named(NamedColor::BrightYellow),
                Color::Named(NamedColor::Blue) => Color::Named(NamedColor::BrightBlue),
                Color::Named(NamedColor::Magenta) => Color::Named(NamedColor::BrightMagenta),
                Color::Named(NamedColor::Cyan) => Color::Named(NamedColor::BrightCyan),
                Color::Named(NamedColor::White) => Color::Named(NamedColor::BrightWhite),
                other => other,
            }
        } else {
            color
        };
        self.color_to_hsla(effective)
    }

    fn color_to_hsla(&self, color: Color) -> Hsla {
        match color {
            Color::Spec(rgb) => rgb_u8(rgb.r, rgb.g, rgb.b),
            Color::Indexed(idx) => self.indexed_color(idx),
            Color::Named(named) => match named {
                NamedColor::Foreground | NamedColor::BrightForeground => self.term_fg,
                NamedColor::DimForeground => {
                    let mut c = self.term_fg;
                    c.a *= 0.65;
                    c
                }
                NamedColor::Background => self.term_bg,
                NamedColor::Cursor => self.cursor_color,
                NamedColor::Black => self.ansi_palette[0],
                NamedColor::Red => self.ansi_palette[1],
                NamedColor::Green => self.ansi_palette[2],
                NamedColor::Yellow => self.ansi_palette[3],
                NamedColor::Blue => self.ansi_palette[4],
                NamedColor::Magenta => self.ansi_palette[5],
                NamedColor::Cyan => self.ansi_palette[6],
                NamedColor::White => self.ansi_palette[7],
                NamedColor::BrightBlack => self.ansi_palette[8],
                NamedColor::BrightRed => self.ansi_palette[9],
                NamedColor::BrightGreen => self.ansi_palette[10],
                NamedColor::BrightYellow => self.ansi_palette[11],
                NamedColor::BrightBlue => self.ansi_palette[12],
                NamedColor::BrightMagenta => self.ansi_palette[13],
                NamedColor::BrightCyan => self.ansi_palette[14],
                NamedColor::BrightWhite => self.ansi_palette[15],
                NamedColor::DimBlack => dim_color(self.ansi_palette[0]),
                NamedColor::DimRed => dim_color(self.ansi_palette[1]),
                NamedColor::DimGreen => dim_color(self.ansi_palette[2]),
                NamedColor::DimYellow => dim_color(self.ansi_palette[3]),
                NamedColor::DimBlue => dim_color(self.ansi_palette[4]),
                NamedColor::DimMagenta => dim_color(self.ansi_palette[5]),
                NamedColor::DimCyan => dim_color(self.ansi_palette[6]),
                NamedColor::DimWhite => dim_color(self.ansi_palette[7]),
            },
        }
    }

    fn indexed_color(&self, idx: u8) -> Hsla {
        match idx {
            0..=15 => self.ansi_palette[idx as usize],
            16..=231 => {
                let n = idx - 16;
                let r = n / 36;
                let g = (n % 36) / 6;
                let b = n % 6;
                let to_level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                rgb_u8(to_level(r), to_level(g), to_level(b))
            }
            232..=255 => {
                let gray = 8 + (idx - 232) * 10;
                rgb_u8(gray, gray, gray)
            }
        }
    }
}

pub fn rgb_alpha(rgb: u32, alpha: u32) -> Hsla {
    rgba((rgb << 8) | (alpha & 0xff)).into()
}

fn rgb_u8(r: u8, g: u8, b: u8) -> Hsla {
    let packed = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xff;
    rgba(packed).into()
}

fn dim_color(mut color: Hsla) -> Hsla {
    color.l *= 0.72;
    color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_themes_and_accents_build_cleanly() {
        for pack in BUILTIN_THEMES {
            for spec in ACCENT_PRESETS {
                let settings = AppSettings {
                    theme_id: pack.id.to_string(),
                    accent_preset: spec.preset,
                    ..AppSettings::default()
                };
                let tokens = ThemeTokens::from_settings(&settings);
                assert_eq!(tokens.ansi_palette.len(), 16);
                assert!(tokens.accent.a > 0.9);
            }
        }
    }

    #[test]
    fn bold_is_bright_setting_controls_ansi_promotion() {
        let mut settings = AppSettings {
            bold_is_bright: true,
            ..AppSettings::default()
        };
        let bright_tokens = ThemeTokens::from_settings(&settings);
        let fg_bright = bright_tokens.resolve_fg(
            Color::Named(NamedColor::Red),
            Color::Named(NamedColor::Background),
            Flags::BOLD,
        );
        assert_eq!(fg_bright, bright_tokens.ansi_palette[9]);

        settings.bold_is_bright = false;
        let base_tokens = ThemeTokens::from_settings(&settings);
        let fg_base = base_tokens.resolve_fg(
            Color::Named(NamedColor::Red),
            Color::Named(NamedColor::Background),
            Flags::BOLD,
        );
        assert_eq!(fg_base, base_tokens.ansi_palette[1]);
    }

    #[test]
    fn custom_m3_seed_hex_overrides_scheme_and_changes_accent() {
        let default_settings = AppSettings::default();
        let default_tokens = ThemeTokens::from_settings(&default_settings);

        let seeded_settings = AppSettings {
            m3_seed_hex: Some("#006d3b".to_string()),
            ..AppSettings::default()
        };
        let seeded_tokens = ThemeTokens::from_settings(&seeded_settings);

        assert!(seeded_tokens.is_dark);
        assert!(seeded_tokens.accent.a > 0.9);
        assert_ne!(seeded_tokens.accent, default_tokens.accent);
    }

    #[test]
    fn bezel_brand_and_appearance_sync_with_app_settings() {
        assert_eq!(
            bezel_appearance_mode(AppearanceMode::Dark),
            bezel::theme::appearance::AppearanceMode::Dark
        );
        assert_eq!(
            bezel_appearance_mode(AppearanceMode::Light),
            bezel::theme::appearance::AppearanceMode::Light
        );

        let default_brand = bezel_brand_from_settings(&AppSettings::default());
        assert!(default_brand.tint.chroma > 0.0);
        assert!(default_brand.accent.chroma > 0.0);
        assert_eq!(default_brand.vibrancy, bezel::theme::Vibrancy::Auto);

        let neutral_mono = AppSettings {
            m3_theme: "monochrome".to_string(),
            accent_preset: AccentPreset::Mono,
            ..AppSettings::default()
        };
        let mono_brand = bezel_brand_from_settings(&neutral_mono);
        assert_eq!(mono_brand.tint, bezel::theme::Tint::NONE);
        assert_eq!(mono_brand.accent, bezel::theme::Tint::NONE);

        let opaque_sky = AppSettings {
            accent_preset: AccentPreset::Sky,
            window_opacity: 1.0,
            ..AppSettings::default()
        };
        let sky_brand = bezel_brand_from_settings(&opaque_sky);
        assert!(sky_brand.accent.chroma > 0.0);
        assert!(sky_brand.tint.chroma > 0.0);
        assert_eq!(sky_brand.vibrancy, bezel::theme::Vibrancy::Off);

        let dark_theme = bezel::theme::Theme::branded(&sky_brand, bezel::theme::Appearance::Dark);
        let light_theme = bezel::theme::Theme::branded(&sky_brand, bezel::theme::Appearance::Light);
        assert_ne!(dark_theme.accent, light_theme.accent);
    }

    #[test]
    fn theme_tokens_align_with_bezel_oklch_neutrals_and_geist_fonts() {
        let dark_settings = AppSettings::default();
        let dark_tokens = ThemeTokens::from_settings(&dark_settings);
        let dark_bezel = bezel_theme_from_settings(&dark_settings);

        assert!(dark_tokens.is_dark);
        assert_eq!(dark_tokens.pane_bg_solid, dark_bezel.surface);
        assert_eq!(dark_tokens.popover_bg, dark_bezel.surface_overlay);
        assert_eq!(dark_tokens.tab_active_bg, dark_bezel.element_active);
        assert_eq!(dark_tokens.tab_hover_bg, dark_bezel.element_hover);
        assert_eq!(dark_tokens.pane_radius, px(bezel::theme::Theme::panel_radius()));
        assert_eq!(ui_font_sans(&dark_bezel).as_ref(), UI_FONT_SANS);
        assert_eq!(ui_font_mono(&dark_bezel).as_ref(), UI_FONT_MONO);
        assert!(!dark_tokens.elevation_shadow().is_empty());

        let light_settings = AppSettings {
            appearance_mode: AppearanceMode::Light,
            ..AppSettings::default()
        };
        let light_tokens = ThemeTokens::from_settings(&light_settings);
        let light_bezel = bezel_theme_from_settings(&light_settings);
        assert!(!light_tokens.is_dark);
        assert_eq!(light_tokens.pane_bg_solid, light_bezel.bg);
        assert_eq!(light_tokens.surface, light_bezel.surface);
        assert_ne!(dark_tokens.pane_bg_solid, light_tokens.pane_bg_solid);
    }

    #[test]
    fn bezel_font_overrides_preserve_system_defaults_when_unregistered() {
        let default_dark = bezel::theme::Theme::for_appearance(bezel::theme::Appearance::Dark);
        let mut fallback = default_dark.clone();
        apply_bezel_font_overrides(&mut fallback, false);
        assert_eq!(fallback.font_sans, default_dark.font_sans);
        assert_eq!(fallback.font_body, default_dark.font_body);
        assert_eq!(fallback.font_mono, default_dark.font_mono);
        assert_ne!(fallback.font_sans.as_ref(), UI_FONT_SANS);
        assert_ne!(fallback.font_mono.as_ref(), UI_FONT_MONO);

        let mut registered = default_dark;
        apply_bezel_font_overrides(&mut registered, true);
        assert_eq!(registered.font_sans.as_ref(), UI_FONT_SANS);
        assert_eq!(registered.font_body.as_ref(), UI_FONT_SANS);
        assert_eq!(registered.font_mono.as_ref(), UI_FONT_MONO);
    }

    #[test]
    fn light_mode_uses_bezel_calibrated_ansi_palette() {
        let light_settings = AppSettings {
            appearance_mode: AppearanceMode::Light,
            ..AppSettings::default()
        };
        let light_tokens = ThemeTokens::from_settings(&light_settings);
        let light_bezel = bezel_theme_from_settings(&light_settings);
        let pack = theme_pack_by_id(&light_settings.theme_id);

        assert!(!light_tokens.is_dark);
        assert_eq!(light_tokens.ansi_palette, light_bezel.terminal_ansi);
        // Light-mode white (index 7) and yellow (index 3) should come from Bezel's calibrated
        // light ANSI palette rather than the dark-only theme pack hexes.
        assert_ne!(light_tokens.ansi_palette[7], rgb_alpha(pack.ansi[7], 0xff));
        assert_ne!(light_tokens.ansi_palette[3], rgb_alpha(pack.ansi[3], 0xff));
    }

    #[test]
    fn pane_padding_xy_and_outer_margin_map_to_theme_tokens() {
        let zero_settings = AppSettings {
            pane_padding: 0.0,
            pane_padding_y: 0.0,
            pane_margin: 0.0,
            floating_cards: false,
            ..AppSettings::default()
        };
        let zero_tokens = ThemeTokens::from_settings(&zero_settings);
        assert_eq!(zero_tokens.pane_padding, px(0.0));
        assert_eq!(zero_tokens.pane_padding_y, px(0.0));
        assert_eq!(zero_tokens.pane_gutter, px(0.0));

        let custom_settings = AppSettings {
            pane_padding: 20.0,
            pane_padding_y: 36.0,
            pane_margin: 28.0,
            floating_cards: false,
            ..AppSettings::default()
        };
        let custom_tokens = ThemeTokens::from_settings(&custom_settings);
        assert_eq!(custom_tokens.pane_padding, gpui::px(20.0));
        assert_eq!(custom_tokens.pane_padding_y, gpui::px(36.0));
        assert_eq!(custom_tokens.pane_gutter, gpui::px(28.0));

        let zoomed_settings = AppSettings {
            app_zoom: 1.5,
            font_size: 14.0,
            pane_padding: 12.0,
            pane_padding_y: 10.0,
            pane_margin: 8.0,
            ..AppSettings::default()
        };
        let zoomed_tokens = ThemeTokens::from_settings(&zoomed_settings);
        assert_eq!(zoomed_tokens.font_size, gpui::px(21.0));
        assert_eq!(zoomed_tokens.pane_padding, gpui::px(18.0));
        assert_eq!(zoomed_tokens.pane_padding_y, gpui::px(15.0));
        assert_eq!(zoomed_tokens.pane_gutter, gpui::px(12.0));
        assert_eq!(
            zoomed_tokens.titlebar_height,
            gpui::px(bezel::theme::Theme::TITLEBAR_HEIGHT * 1.5)
        );
    }

    #[test]
    fn vertical_rhythm_helpers_snap_to_baseline_and_scale_across_zoom_levels() {
        let zooms = [0.70_f32, 0.85, 1.0, 1.25, 1.5, 1.75];
        let mut prev_unit = 0.0_f32;
        let mut prev_code = 0.0_f32;
        let mut prev_prose = 0.0_f32;
        let mut prev_row = 0.0_f32;

        for zoom in zooms {
            let unit = rhythm_unit_for_zoom(zoom);
            let code = f32::from(code_line_height_for_zoom(zoom));
            let prose = f32::from(prose_line_height_for_zoom(zoom));
            let row = f32::from(compact_row_height_for_zoom(zoom));

            // Strictly scales upward with zoom
            assert!(unit > prev_unit);
            assert!(code > prev_code);
            assert!(prose > prev_prose);
            assert!(row > prev_row);

            // Exact integer multiples of the baseline rhythm unit
            assert!(((code / unit) - (code / unit).round()).abs() < 1e-4);
            assert!(((prose / unit) - (prose / unit).round()).abs() < 1e-4);
            assert!(((row / unit) - (row / unit).round()).abs() < 1e-4);

            // Typographic hierarchy: code < prose < compact table row
            assert!(code < prose);
            assert!(prose < row);

            prev_unit = unit;
            prev_code = code;
            prev_prose = prose;
            prev_row = row;
        }

        // Exact 1.0x reference values: 4px unit -> 20px code (5u), 24px prose (6u), 28px row (7u)
        assert!((rhythm_unit_for_zoom(1.0) - 4.0).abs() < 1e-5);
        assert!((f32::from(code_line_height_for_zoom(1.0)) - 20.0).abs() < 1e-5);
        assert!((f32::from(prose_line_height_for_zoom(1.0)) - 24.0).abs() < 1e-5);
        assert!((f32::from(compact_row_height_for_zoom(1.0)) - 28.0).abs() < 1e-5);

        // Out-of-bounds & non-finite zoom factors clamp cleanly
        assert!((rhythm_unit_for_zoom(f32::NAN) - rhythm_unit_for_zoom(DEFAULT_APP_ZOOM)).abs() < 1e-5);
        assert!((rhythm_unit_for_zoom(0.1) - rhythm_unit_for_zoom(MIN_APP_ZOOM)).abs() < 1e-5);
        assert!((rhythm_unit_for_zoom(5.0) - rhythm_unit_for_zoom(MAX_APP_ZOOM)).abs() < 1e-5);

        // Live atomic-backed helpers match current app_zoom()
        let active_zoom = app_zoom();
        assert!((rhythm_unit() - rhythm_unit_for_zoom(active_zoom)).abs() < 1e-5);
        assert_eq!(code_line_height(), code_line_height_for_zoom(active_zoom));
        assert_eq!(prose_line_height(), prose_line_height_for_zoom(active_zoom));
        assert_eq!(compact_row_height(), compact_row_height_for_zoom(active_zoom));
    }

    #[test]
    fn chrome_contrast_scales_bezel_and_theme_token_borders_monotonically() {
        let low = AppSettings {
            chrome_contrast: 0.7,
            ..AppSettings::default()
        };
        let default = AppSettings {
            chrome_contrast: 1.0,
            ..AppSettings::default()
        };
        let high = AppSettings {
            chrome_contrast: 1.4,
            ..AppSettings::default()
        };

        let bt_low = bezel_theme_from_settings(&low);
        let bt_default = bezel_theme_from_settings(&default);
        let bt_high = bezel_theme_from_settings(&high);

        assert!(bt_low.border.a < bt_default.border.a);
        assert!(bt_default.border.a < bt_high.border.a);
        assert!(bt_low.border_faint.a < bt_default.border_faint.a);
        assert!(bt_default.border_faint.a < bt_high.border_faint.a);
        assert!(bt_low.border_strong.a < bt_default.border_strong.a);
        assert!(bt_default.border_strong.a < bt_high.border_strong.a);
        assert!(bt_low.element_hover.a < bt_default.element_hover.a);
        assert!(bt_default.element_hover.a < bt_high.element_hover.a);
        assert!(bt_low.element_active.a < bt_default.element_active.a);
        assert!(bt_default.element_active.a < bt_high.element_active.a);

        let tokens_low = ThemeTokens::from_settings(&low);
        let tokens_default = ThemeTokens::from_settings(&default);
        let tokens_high = ThemeTokens::from_settings(&high);

        assert!(tokens_low.pane_border.a < tokens_default.pane_border.a);
        assert!(tokens_default.pane_border.a < tokens_high.pane_border.a);
    }

    #[test]
    fn unified_themes_sync_app_terminal_and_agent_surfaces_cleanly() {
        for spec in UNIFIED_THEMES {
            let mut settings = AppSettings::default();
            apply_unified_theme(&mut settings, spec);
            assert_eq!(
                active_unified_theme_id(&settings),
                Some(spec.id),
                "preset {} must round-trip as active",
                spec.id
            );
            assert_eq!(settings.appearance_mode, spec.appearance_mode);
            assert_eq!(settings.theme_id, spec.terminal_theme_id);
            let bt = bezel_theme_from_settings(&settings);
            assert_eq!(bt.appearance.is_dark(), matches!(spec.appearance_mode, AppearanceMode::Dark));
            let tokens = ThemeTokens::from_settings(&settings);
            assert_eq!(tokens.is_dark, matches!(spec.appearance_mode, AppearanceMode::Dark));
        }

        // Overriding terminal scheme independently drops preset match to Custom (`None`).
        let mut custom = AppSettings::default();
        apply_unified_theme(&mut custom, &UNIFIED_THEMES[0]);
        assert_eq!(active_unified_theme_id(&custom), Some("tokyo-night"));
        custom.theme_id = "gruvbox-dark".to_string();
        assert_eq!(active_unified_theme_id(&custom), None);
    }
}
