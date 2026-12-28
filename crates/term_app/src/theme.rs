use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{ActiveTheme as _, Theme as KitTheme, ThemeMode};
use gpui_kit::{
    App, BoxShadow, Global, Hsla, Pixels, Rgba, SharedString, WindowBackgroundAppearance, point,
};
use term_core::{
    AccentPreset, AppSettings, AppearanceMode, ColorAdjustments, DEFAULT_APP_ZOOM,
    DEFAULT_CHROME_CONTRAST, LayoutMode, MAX_APP_ZOOM, MAX_CHROME_CONTRAST, MIN_APP_ZOOM,
    MIN_CHROME_CONTRAST, RailSide, UiDensity, WindowMaterial,
};
use std::sync::atomic::{AtomicU32, Ordering};

pub const UI_FONT_SANS: &str = ".SystemUIFont";
pub const UI_FONT_MONO: &str = "Menlo";

static APP_ZOOM_BITS: AtomicU32 = AtomicU32::new(DEFAULT_APP_ZOOM.to_bits());

#[inline]
pub fn app_zoom() -> f32 {
    let raw = f32::from_bits(APP_ZOOM_BITS.load(Ordering::Relaxed));
    if raw.is_finite() {
        raw.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM)
    } else {
        DEFAULT_APP_ZOOM
    }
}

#[inline]
pub fn set_app_zoom_atomic(zoom: f32) {
    let clamped = if zoom.is_finite() {
        (zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM) * 100.0).round() / 100.0
    } else {
        DEFAULT_APP_ZOOM
    };
    APP_ZOOM_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

#[inline]
pub fn px(value: f32) -> Pixels {
    gpui_kit::px(value * app_zoom())
}

pub fn window_background_for_material(material: WindowMaterial) -> WindowBackgroundAppearance {
    match material {
        WindowMaterial::Solid => WindowBackgroundAppearance::Opaque,
        WindowMaterial::LiquidGlass => WindowBackgroundAppearance::Blurred,
        WindowMaterial::Clear => WindowBackgroundAppearance::Transparent,
    }
}

/// Subtle ambient elevation for the active sidebar tab card in Rail mode.
pub fn rail_card_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: Hsla::black().opacity(0.24),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(3.0)),
            blur_radius: gpui_kit::px(12.0),
            spread_radius: gpui_kit::px(-2.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(0.14),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(1.0)),
            blur_radius: gpui_kit::px(3.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Calm native macOS elevation for floating glass pills, sheets, and trays.
pub fn floating_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: Hsla::black().opacity(0.28),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(10.0)),
            blur_radius: gpui_kit::px(28.0),
            spread_radius: gpui_kit::px(-4.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(0.18),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(2.0)),
            blur_radius: gpui_kit::px(6.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Upward-casting drop shadow for full-extended edge-to-edge bottom chat bars.
pub fn top_dock_shadows(is_dark: bool) -> Vec<BoxShadow> {
    let (ambient_a, contact_a) = if is_dark {
        (0.46, 0.24)
    } else {
        (0.14, 0.08)
    };
    vec![
        BoxShadow {
            color: Hsla::black().opacity(ambient_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(-10.0)),
            blur_radius: gpui_kit::px(28.0),
            spread_radius: gpui_kit::px(-2.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(contact_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(-2.0)),
            blur_radius: gpui_kit::px(8.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Soft pillowy elevation for conversational chat-bubble composer containers.
pub fn bubble_composer_shadows(is_dark: bool) -> Vec<BoxShadow> {
    let (ambient_a, contact_a) = if is_dark {
        (0.32, 0.16)
    } else {
        (0.12, 0.06)
    };
    vec![
        BoxShadow {
            color: Hsla::black().opacity(ambient_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(8.0)),
            blur_radius: gpui_kit::px(24.0),
            spread_radius: gpui_kit::px(-4.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(contact_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(2.0)),
            blur_radius: gpui_kit::px(6.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Subtle elevation for modal dialogs (Settings, Command Palette).
pub fn modal_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: Hsla::black().opacity(0.42),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(24.0)),
            blur_radius: gpui_kit::px(64.0),
            spread_radius: gpui_kit::px(-12.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(0.22),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(4.0)),
            blur_radius: gpui_kit::px(12.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Crisp, restrained elevation for context menus, submenus, and compact popovers.
pub fn popover_shadows(is_dark: bool) -> Vec<BoxShadow> {
    let (ambient_a, contact_a, ambient_y, ambient_blur) = if is_dark {
        (0.46, 0.26, 10.0, 28.0)
    } else {
        (0.15, 0.08, 8.0, 22.0)
    };
    vec![
        BoxShadow {
            color: Hsla::black().opacity(ambient_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(ambient_y)),
            blur_radius: gpui_kit::px(ambient_blur),
            spread_radius: gpui_kit::px(-5.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(contact_a),
            offset: point(gpui_kit::px(0.0), gpui_kit::px(2.0)),
            blur_radius: gpui_kit::px(6.0),
            spread_radius: gpui_kit::px(0.0),
            inset: false,
        },
    ]
}

/// Returns a crisp high-contrast ink color legible on top of `bg`.
pub fn legible_on(bg: Hsla, dark_ink: Hsla, light_ink: Hsla) -> Hsla {
    let rgba: Rgba = bg.into();
    let luma = 0.2126 * rgba.r + 0.7152 * rgba.g + 0.0722 * rgba.b;
    if luma > 0.52 { dark_ink } else { light_ink }
}

/// Mix two colors linearly in RGBA space.
pub fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let ra: Rgba = a.into();
    let rb: Rgba = b.into();
    Rgba {
        r: ra.r + (rb.r - ra.r) * t,
        g: ra.g + (rb.g - ra.g) * t,
        b: ra.b + (rb.b - ra.b) * t,
        a: ra.a + (rb.a - ra.a) * t,
    }
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeCategory {
    Glass,
    Midnight,
    WarmCraft,
    Vivid,
    Daylight,
}

impl ThemeCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Glass => "Glass & Minimal",
            Self::Midnight => "Midnight & Indigo",
            Self::WarmCraft => "Warm & Craft",
            Self::Vivid => "Vivid & Synth",
            Self::Daylight => "Daylight & Paper",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePack {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub category: ThemeCategory,
    pub appearance: AppearanceMode,
    #[allow(dead_code)]
    pub accent_hue: f32,
    #[allow(dead_code)]
    pub accent_chroma: f32,
    pub cursor_rgb: u32,
    pub selection_rgb: u32,
    pub term_fg: u32,
    pub term_bg: u32,
    pub ansi: [u32; 16],
}

impl ThemePack {
    /// Returns a calibrated, high-contrast signature UI accent for this palette
    /// (separate from `selection_rgb`, which is often a muted background tint).
    pub fn accent_rgb(&self) -> u32 {
        match self.id {
            "obsidian-liquid" => 0x6B93D6,
            "slate-glass" => 0x60A5FA,
            "vesper" => 0xFFC799,
            "mono-ink" => 0xD8DCE4,
            "graphite-velvet" => 0x34D399,
            "tokyo-night" | "tokyo-storm" => 0x7AA2F7,
            "catppuccin" => 0xCBA6F7,
            "catppuccin-macchiato" => 0xC6A0F6,
            "nord" => 0x88C0D0,
            "kanagawa-wave" => 0x7E9CD8,
            "one-dark-pro" => 0x61AFEF,
            "solarized-dark" => 0x2AA198,
            "amber-obsidian" => 0xF2B857,
            "gruvbox-dark" => 0xFABD2F,
            "rose-pine" => 0xEBBCBA,
            "rose-pine-moon" => 0xEA9A97,
            "everforest-dark" => 0xA7C080,
            "kanagawa-dragon" => 0x8BA4B0,
            "dracula-glass" => 0xBD93F9,
            "synthwave-midnight" => 0xFF5FA2,
            "cyber-emerald" => 0x34F5B8,
            "alabaster-paper" => 0x2563EB,
            "catppuccin-latte" => 0x7287FD,
            "rose-pine-dawn" => 0xB4637A,
            "gruvbox-light" => 0xAF3A03,
            "solarized-light" => 0x268BD2,
            _ => self.cursor_rgb,
        }
    }
}

/// 26 curated Color Schemes covering translucent dark glass, midnight indigo,
/// warm craft, vivid neon, and crisp daylight paper palettes.
pub const THEME_PACKS: &[ThemePack] = &[
    // ── Glass & Minimal ──────────────────────────────────────────────────
    ThemePack {
        id: "obsidian-liquid",
        name: "Obsidian Liquid",
        subtitle: "Neutral obsidian glass with quiet steel-blue accent",
        category: ThemeCategory::Glass,
        appearance: AppearanceMode::Dark,
        accent_hue: 242.0,
        accent_chroma: 0.11,
        cursor_rgb: 0xD8E2F0,
        selection_rgb: 0x5B7CB8,
        term_fg: 0xE6EAF0,
        term_bg: 0x0D0F13,
        ansi: [
            0x1C2027, 0xE87E86, 0x76CE9B, 0xE2BF7D, 0x7AA6E8, 0xB89AE6, 0x73C7D9, 0xCFD6E0,
            0x565F6E, 0xF29BA1, 0x93DDB1, 0xEBD09B, 0x96BAF0, 0xCBB2F0, 0x92D7E5, 0xF3F6FA,
        ],
    },
    ThemePack {
        id: "slate-glass",
        name: "Slate Glass",
        subtitle: "Cool translucent slate with warm amber accents",
        category: ThemeCategory::Glass,
        appearance: AppearanceMode::Dark,
        accent_hue: 68.0,
        accent_chroma: 0.14,
        cursor_rgb: 0xE8B968,
        selection_rgb: 0x5B8AF0,
        term_fg: 0xE6EDF7,
        term_bg: 0x0E131B,
        ansi: [
            0x1E2532, 0xF38BA8, 0x7AD896, 0xE8B968, 0x7EA8F8, 0xC5A3FF, 0x76D5E8, 0xD2DCEB,
            0x56647B, 0xFF9EB5, 0x94E6AE, 0xF4CB82, 0x9BC0FF, 0xD6BCFF, 0x98E4F4, 0xF5F8FD,
        ],
    },
    ThemePack {
        id: "vesper",
        name: "Vesper",
        subtitle: "Matte studio black with peppermint & soft apricot",
        category: ThemeCategory::Glass,
        appearance: AppearanceMode::Dark,
        accent_hue: 62.0,
        accent_chroma: 0.13,
        cursor_rgb: 0xFFC799,
        selection_rgb: 0x99FFE4,
        term_fg: 0xEAEAEA,
        term_bg: 0x101010,
        ansi: [
            0x1C1C1C, 0xF5A191, 0x99FFE4, 0xFFC799, 0xA0A0A0, 0xFFC799, 0x99FFE4, 0xD4D4D4,
            0x505050, 0xFF8080, 0xB5FFEC, 0xFFD9B8, 0xBDBDBD, 0xFFD9B8, 0xB5FFEC, 0xFFFFFF,
        ],
    },
    ThemePack {
        id: "mono-ink",
        name: "Mono Ink",
        subtitle: "Pure achromatic contrast for zero distraction",
        category: ThemeCategory::Glass,
        appearance: AppearanceMode::Dark,
        accent_hue: 0.0,
        accent_chroma: 0.0,
        cursor_rgb: 0xF2F2F2,
        selection_rgb: 0x6E7684,
        term_fg: 0xECEEF2,
        term_bg: 0x0C0D10,
        ansi: [
            0x26282E, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xD7DAE0,
            0x5C6370, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xFFFFFF,
        ],
    },
    ThemePack {
        id: "graphite-velvet",
        name: "Graphite Velvet",
        subtitle: "Neutral carbon velvet with emerald status cues",
        category: ThemeCategory::Glass,
        appearance: AppearanceMode::Dark,
        accent_hue: 162.0,
        accent_chroma: 0.12,
        cursor_rgb: 0x5EEAD4,
        selection_rgb: 0x34D399,
        term_fg: 0xE4E7EC,
        term_bg: 0x121417,
        ansi: [
            0x23272E, 0xF87171, 0x4ADE80, 0xFBBF24, 0x60A5FA, 0xC084FC, 0x2DD4BF, 0xD1D5DB,
            0x525866, 0xFCA5A5, 0x86EFAC, 0xFDE68A, 0x93C5FD, 0xD8B4FE, 0x5EEAD4, 0xF9FAFB,
        ],
    },

    // ── Midnight & Indigo ────────────────────────────────────────────────
    ThemePack {
        id: "tokyo-night",
        name: "Tokyo Night",
        subtitle: "Deep indigo glass with crisp lavender & cyan",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 265.0,
        accent_chroma: 0.14,
        cursor_rgb: 0xC0CAF5,
        selection_rgb: 0x7AA2F7,
        term_fg: 0xC0CAF5,
        term_bg: 0x10131F,
        ansi: [
            0x15161E, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6,
            0x414868, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xC0CAF5,
        ],
    },
    ThemePack {
        id: "tokyo-storm",
        name: "Tokyo Storm",
        subtitle: "Soft stormy navy with electric periwinkle",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 245.0,
        accent_chroma: 0.14,
        cursor_rgb: 0x7AA2F7,
        selection_rgb: 0x3D59A1,
        term_fg: 0xC0CAF5,
        term_bg: 0x1B1F30,
        ansi: [
            0x1D202F, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6,
            0x414868, 0xFF899D, 0xB9F27C, 0xFF9E64, 0x7DA6FF, 0xC0A4FF, 0xB4F9F8, 0xDDE5FF,
        ],
    },
    ThemePack {
        id: "catppuccin",
        name: "Catppuccin Mocha",
        subtitle: "Velvety charcoal with pastel mauve & sapphire",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 292.0,
        accent_chroma: 0.13,
        cursor_rgb: 0xF5E0DC,
        selection_rgb: 0xCBA6F7,
        term_fg: 0xCDD6F4,
        term_bg: 0x151521,
        ansi: [
            0x45475A, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xBAC2DE,
            0x585B70, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xA6ADC8,
        ],
    },
    ThemePack {
        id: "catppuccin-macchiato",
        name: "Catppuccin Macchiato",
        subtitle: "Deeper twilight slate with rosewater highlights",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 315.0,
        accent_chroma: 0.12,
        cursor_rgb: 0xF4DBD6,
        selection_rgb: 0xC6A0F6,
        term_fg: 0xCAD3F5,
        term_bg: 0x1C1F2E,
        ansi: [
            0x494D64, 0xED8796, 0xA6DA95, 0xEED49F, 0x8AADF4, 0xF5BDE6, 0x8BD5CA, 0xB8C0E0,
            0x5B6078, 0xED8796, 0xA6DA95, 0xEED49F, 0x8AADF4, 0xF5BDE6, 0x8BD5CA, 0xA5ADCB,
        ],
    },
    ThemePack {
        id: "nord",
        name: "Nord Frost",
        subtitle: "Arctic polar night with glacial frost cyan",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 215.0,
        accent_chroma: 0.11,
        cursor_rgb: 0x88C0D0,
        selection_rgb: 0x5E81AC,
        term_fg: 0xECEFF4,
        term_bg: 0x1A1F29,
        ansi: [
            0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0,
            0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4,
        ],
    },
    ThemePack {
        id: "kanagawa-wave",
        name: "Kanagawa Wave",
        subtitle: "Hokusai sumi-ink with wave blue & autumn red",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 255.0,
        accent_chroma: 0.12,
        cursor_rgb: 0xC8C093,
        selection_rgb: 0x2D4F67,
        term_fg: 0xDCD7BA,
        term_bg: 0x16161D,
        ansi: [
            0x16161D, 0xC34043, 0x76946A, 0xC0A36E, 0x7E9CD8, 0x957FB8, 0x6A9589, 0xC8C093,
            0x727169, 0xE82424, 0x98BB6C, 0xE6C384, 0x7FB4CA, 0x938AA9, 0x7AA89F, 0xDCD7BA,
        ],
    },
    ThemePack {
        id: "one-dark-pro",
        name: "One Dark Pro",
        subtitle: "Classic developer charcoal with coral & sky",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 235.0,
        accent_chroma: 0.13,
        cursor_rgb: 0x528BFF,
        selection_rgb: 0x3E4451,
        term_fg: 0xABB2BF,
        term_bg: 0x181B21,
        ansi: [
            0x282C34, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xABB2BF,
            0x5C6370, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xFFFFFF,
        ],
    },
    ThemePack {
        id: "solarized-dark",
        name: "Solarized Dark",
        subtitle: "Precision deep ocean teal with balanced contrast",
        category: ThemeCategory::Midnight,
        appearance: AppearanceMode::Dark,
        accent_hue: 205.0,
        accent_chroma: 0.13,
        cursor_rgb: 0x2AA198,
        selection_rgb: 0x073642,
        term_fg: 0x93A1A1,
        term_bg: 0x00212B,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5,
            0x586E75, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
        ],
    },

    // ── Warm & Craft ─────────────────────────────────────────────────────
    ThemePack {
        id: "amber-obsidian",
        name: "Amber Obsidian",
        subtitle: "Graphite obsidian with warm gold dock accents",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 56.0,
        accent_chroma: 0.15,
        cursor_rgb: 0xF2B857,
        selection_rgb: 0xD98F30,
        term_fg: 0xEFECE6,
        term_bg: 0x111214,
        ansi: [
            0x27282B, 0xE57373, 0x81C784, 0xF2B857, 0x64B5F6, 0xBA68C8, 0x4DD0E1, 0xDCD7CE,
            0x5C6069, 0xEF9A9A, 0xA5D6A7, 0xFFD54F, 0x90CAF9, 0xCE93D8, 0x80DEEA, 0xFAFAFA,
        ],
    },
    ThemePack {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        subtitle: "Warm espresso timber with retro ochre & aqua",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 52.0,
        accent_chroma: 0.14,
        cursor_rgb: 0xFABD2F,
        selection_rgb: 0x504945,
        term_fg: 0xEBDBB2,
        term_bg: 0x1D2021,
        ansi: [
            0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984,
            0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2,
        ],
    },
    ThemePack {
        id: "rose-pine",
        name: "Rosé Pine",
        subtitle: "Soho dark velvet with rose gold, foam & iris",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 16.0,
        accent_chroma: 0.11,
        cursor_rgb: 0xEBBCBA,
        selection_rgb: 0x403D52,
        term_fg: 0xE0DEF4,
        term_bg: 0x15131F,
        ansi: [
            0x26233A, 0xEB6F92, 0x31748F, 0xF6C177, 0x9CCFD8, 0xC4A7E7, 0xEBBCBA, 0xE0DEF4,
            0x6E6A86, 0xEB6F92, 0x31748F, 0xF6C177, 0x9CCFD8, 0xC4A7E7, 0xEBBCBA, 0xE0DEF4,
        ],
    },
    ThemePack {
        id: "rose-pine-moon",
        name: "Rosé Pine Moon",
        subtitle: "Moonlit twilight indigo with muted gold & rose",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 350.0,
        accent_chroma: 0.12,
        cursor_rgb: 0xEA9A97,
        selection_rgb: 0x44415A,
        term_fg: 0xE0DEF4,
        term_bg: 0x1D1B2D,
        ansi: [
            0x393552, 0xEB6F92, 0x3E8FB0, 0xF6C177, 0x9CCFD8, 0xC4A7E7, 0xEA9A97, 0xE0DEF4,
            0x6E6A86, 0xEB6F92, 0x3E8FB0, 0xF6C177, 0x9CCFD8, 0xC4A7E7, 0xEA9A97, 0xE0DEF4,
        ],
    },
    ThemePack {
        id: "everforest-dark",
        name: "Everforest Dark",
        subtitle: "Calm mossy pine with sage green & warm sand",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 122.0,
        accent_chroma: 0.11,
        cursor_rgb: 0xA7C080,
        selection_rgb: 0x475258,
        term_fg: 0xD3C6AA,
        term_bg: 0x1E2528,
        ansi: [
            0x2E383C, 0xE67E80, 0xA7C080, 0xDBBC7F, 0x7FBBB3, 0xD699B6, 0x83C092, 0xD3C6AA,
            0x5C6A72, 0xE67E80, 0xA7C080, 0xDBBC7F, 0x7FBBB3, 0xD699B6, 0x83C092, 0xEFE7D4,
        ],
    },
    ThemePack {
        id: "kanagawa-dragon",
        name: "Kanagawa Dragon",
        subtitle: "Deep charcoal ink with muted jade & lotus",
        category: ThemeCategory::WarmCraft,
        appearance: AppearanceMode::Dark,
        accent_hue: 145.0,
        accent_chroma: 0.09,
        cursor_rgb: 0xC5C9C5,
        selection_rgb: 0x2D4F67,
        term_fg: 0xC5C9C5,
        term_bg: 0x141312,
        ansi: [
            0x0D0C0C, 0xC4746E, 0x8A9A7B, 0xC4B28A, 0x8BA4B0, 0xA292A3, 0x8EA4A2, 0xC8C093,
            0x625E5A, 0xE46876, 0x87A987, 0xE6C384, 0x7FB4CA, 0x938AA9, 0x7AA89F, 0xC5C9C5,
        ],
    },

    // ── Vivid & Synth ────────────────────────────────────────────────────
    ThemePack {
        id: "dracula-glass",
        name: "Dracula Glass",
        subtitle: "Rich nocturnal plum with vivid magenta & mint",
        category: ThemeCategory::Vivid,
        appearance: AppearanceMode::Dark,
        accent_hue: 300.0,
        accent_chroma: 0.16,
        cursor_rgb: 0xFF79C6,
        selection_rgb: 0x44475A,
        term_fg: 0xF8F8F2,
        term_bg: 0x181A24,
        ansi: [
            0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2,
            0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF,
        ],
    },
    ThemePack {
        id: "synthwave-midnight",
        name: "Synthwave Midnight",
        subtitle: "Deep ultraviolet glass with laser cyan & sunset pink",
        category: ThemeCategory::Vivid,
        appearance: AppearanceMode::Dark,
        accent_hue: 335.0,
        accent_chroma: 0.18,
        cursor_rgb: 0xFF5FA2,
        selection_rgb: 0x362B5A,
        term_fg: 0xF2ECFF,
        term_bg: 0x130E22,
        ansi: [
            0x241B3E, 0xFF5C8A, 0x5EF2B8, 0xFFE169, 0x5CC8FF, 0xD67BFF, 0x46F0F5, 0xE8E0F8,
            0x6B5B95, 0xFF7EA5, 0x82F7CC, 0xFFEB94, 0x85D7FF, 0xE29DFF, 0x7BF6FA, 0xFFFFFF,
        ],
    },
    ThemePack {
        id: "cyber-emerald",
        name: "Cyber Emerald",
        subtitle: "Deep obsidian matrix with luminous emerald & teal",
        category: ThemeCategory::Vivid,
        appearance: AppearanceMode::Dark,
        accent_hue: 158.0,
        accent_chroma: 0.16,
        cursor_rgb: 0x34F5B8,
        selection_rgb: 0x164E43,
        term_fg: 0xDFF7EE,
        term_bg: 0x0A1311,
        ansi: [
            0x162622, 0xFF6B7F, 0x34F5B8, 0xF6D365, 0x53B8FF, 0xC084FC, 0x38E8E1, 0xC8E6DC,
            0x4A6B62, 0xFF8CA0, 0x6AF8CB, 0xFBE18D, 0x7ECBFF, 0xD6ABFF, 0x6CF2EC, 0xF2FFFA,
        ],
    },

    // ── Daylight & Paper (Light Mode) ────────────────────────────────────
    ThemePack {
        id: "alabaster-paper",
        name: "Alabaster Paper",
        subtitle: "Crisp editorial daylight white with cobalt accents",
        category: ThemeCategory::Daylight,
        appearance: AppearanceMode::Light,
        accent_hue: 250.0,
        accent_chroma: 0.15,
        cursor_rgb: 0x2563EB,
        selection_rgb: 0x93C5FD,
        term_fg: 0x1C2026,
        term_bg: 0xF7F8FA,
        ansi: [
            0x1C2026, 0xC9372C, 0x227848, 0xA86400, 0x2563EB, 0x7C3AED, 0x0E7490, 0x64748B,
            0x475569, 0xDC2626, 0x16A34A, 0xCA8A04, 0x3B82F6, 0x9333EA, 0x0891B2, 0x0F172A,
        ],
    },
    ThemePack {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        subtitle: "Warm porcelain daylight with soft lavender & sky",
        category: ThemeCategory::Daylight,
        appearance: AppearanceMode::Light,
        accent_hue: 280.0,
        accent_chroma: 0.14,
        cursor_rgb: 0xDC8A78,
        selection_rgb: 0xACB0BE,
        term_fg: 0x4C4F69,
        term_bg: 0xEFF1F5,
        ansi: [
            0x5C5F77, 0xD20F39, 0x40A02B, 0xDF8E1D, 0x1E66F5, 0xEA76CB, 0x179299, 0xACB0BE,
            0x6C6F85, 0xD20F39, 0x40A02B, 0xDF8E1D, 0x1E66F5, 0xEA76CB, 0x179299, 0x4C4F69,
        ],
    },
    ThemePack {
        id: "rose-pine-dawn",
        name: "Rosé Pine Dawn",
        subtitle: "Warm sunlit parchment with rose clay & pine teal",
        category: ThemeCategory::Daylight,
        appearance: AppearanceMode::Light,
        accent_hue: 12.0,
        accent_chroma: 0.12,
        cursor_rgb: 0xD7827E,
        selection_rgb: 0xDFDAD9,
        term_fg: 0x575279,
        term_bg: 0xFAF4ED,
        ansi: [
            0x575279, 0xB4637A, 0x286983, 0xEA9D34, 0x56949F, 0x907AA9, 0xD7827E, 0x797593,
            0x9893A5, 0xB4637A, 0x286983, 0xEA9D34, 0x56949F, 0x907AA9, 0xD7827E, 0x575279,
        ],
    },
    ThemePack {
        id: "gruvbox-light",
        name: "Gruvbox Light",
        subtitle: "Warm vintage cream paper with rich sienna & forest",
        category: ThemeCategory::Daylight,
        appearance: AppearanceMode::Light,
        accent_hue: 42.0,
        accent_chroma: 0.14,
        cursor_rgb: 0xAF3A03,
        selection_rgb: 0xD5C4A1,
        term_fg: 0x3C3836,
        term_bg: 0xFBF1C7,
        ansi: [
            0x3C3836, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0x7C6F64,
            0x928374, 0x9D0006, 0x79740E, 0xB57614, 0x076678, 0x8F3F71, 0x427B58, 0x282828,
        ],
    },
    ThemePack {
        id: "solarized-light",
        name: "Solarized Light",
        subtitle: "Classic precision cream with low-glare ink",
        category: ThemeCategory::Daylight,
        appearance: AppearanceMode::Light,
        accent_hue: 210.0,
        accent_chroma: 0.14,
        cursor_rgb: 0x268BD2,
        selection_rgb: 0xEEE8D5,
        term_fg: 0x586E75,
        term_bg: 0xFDF6E3,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0x657B83,
            0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0x002B36,
        ],
    },
];

/// Complete cohesive Design Schema presets combining Layout + Material + Mode +
/// Color Scheme + Opacity + Corner Radius + Padding + Density + Color Tuning.
#[derive(Debug, Clone, Copy)]
pub struct DesignSchema {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub layout: LayoutMode,
    pub rail_side: RailSide,
    pub material: WindowMaterial,
    pub appearance: AppearanceMode,
    pub theme_id: &'static str,
    pub window_opacity: f32,
    pub pane_opacity: f32,
    pub pane_radius: f32,
    pub pane_padding: f32,
    pub density: UiDensity,
    pub adjustments: ColorAdjustments,
}

impl DesignSchema {
    pub fn apply_to(&self, settings: &mut AppSettings) {
        settings.design_schema_id = self.id.to_string();
        settings.layout = self.layout;
        settings.rail_side = self.rail_side;
        settings.window_material = self.material;
        settings.appearance_mode = self.appearance;
        settings.theme_id = self.theme_id.to_string();
        settings.window_opacity = self.window_opacity;
        settings.pane_opacity = self.pane_opacity;
        settings.pane_radius = self.pane_radius;
        settings.pane_padding = self.pane_padding;
        settings.ui_density = self.density;
        settings.color_adjustments = self.adjustments;
        settings.clamp();
    }
}

pub const DESIGN_SCHEMAS: &[DesignSchema] = &[
    DesignSchema {
        id: "arc-studio",
        name: "Arc Studio",
        tagline: "Translucent left rail + neutral obsidian glass",
        layout: LayoutMode::Rail,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "obsidian-liquid",
        window_opacity: 0.80,
        pane_opacity: 0.88,
        pane_radius: 9.0,
        pane_padding: 12.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            warmth: 0.0,
        },
    },
    DesignSchema {
        id: "apple-liquid-glass",
        name: "Apple Liquid Glass",
        tagline: "Floating top glass island over full-bleed obsidian",
        layout: LayoutMode::Float,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "obsidian-liquid",
        window_opacity: 0.68,
        pane_opacity: 0.78,
        pane_radius: 12.0,
        pane_padding: 14.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.01,
            contrast: 0.04,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.06,
            warmth: -0.02,
        },
    },
    DesignSchema {
        id: "ghostty-minimal",
        name: "Ghostty Minimal",
        tagline: "Crisp Studio bar + matte Vesper canvas",
        layout: LayoutMode::Studio,
        rail_side: RailSide::Left,
        material: WindowMaterial::Clear,
        appearance: AppearanceMode::Dark,
        theme_id: "vesper",
        window_opacity: 0.90,
        pane_opacity: 0.94,
        pane_radius: 9.0,
        pane_padding: 12.0,
        density: UiDensity::Compact,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.03,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            warmth: 0.01,
        },
    },
    DesignSchema {
        id: "hyper-dock",
        name: "Hyper Dock",
        tagline: "Fixed bottom glass dock + neutral obsidian",
        layout: LayoutMode::Dock,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "obsidian-liquid",
        window_opacity: 0.76,
        pane_opacity: 0.86,
        pane_radius: 11.0,
        pane_padding: 14.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.02,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.02,
            warmth: 0.0,
        },
    },
    DesignSchema {
        id: "tokyo-neon-glass",
        name: "Tokyo Neon Glass",
        tagline: "Indigo night glass with floating island & crisp cyan",
        layout: LayoutMode::Float,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "tokyo-night",
        window_opacity: 0.72,
        pane_opacity: 0.80,
        pane_radius: 12.0,
        pane_padding: 14.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.03,
            gamma: 1.0,
            saturation: 0.06,
            vibrance: 0.08,
            warmth: -0.02,
        },
    },
    DesignSchema {
        id: "nordic-frost",
        name: "Nordic Frost",
        tagline: "Glacial Studio frame + cool arctic slate glass",
        layout: LayoutMode::Studio,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "nord",
        window_opacity: 0.76,
        pane_opacity: 0.84,
        pane_radius: 11.0,
        pane_padding: 14.0,
        density: UiDensity::Spacious,
        adjustments: ColorAdjustments {
            brightness: 0.02,
            contrast: 0.0,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.04,
            warmth: -0.03,
        },
    },
    DesignSchema {
        id: "rose-atelier",
        name: "Rosé Atelier",
        tagline: "Soho velvet rail with spacious breathing room",
        layout: LayoutMode::Rail,
        rail_side: RailSide::Left,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "rose-pine",
        window_opacity: 0.80,
        pane_opacity: 0.86,
        pane_radius: 11.0,
        pane_padding: 14.0,
        density: UiDensity::Spacious,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            saturation: 0.02,
            vibrance: 0.04,
            warmth: 0.02,
        },
    },
    DesignSchema {
        id: "gruvbox-craft",
        name: "Gruvbox Craft",
        tagline: "Warm retro espresso + fixed bottom dock",
        layout: LayoutMode::Dock,
        rail_side: RailSide::Left,
        material: WindowMaterial::Clear,
        appearance: AppearanceMode::Dark,
        theme_id: "gruvbox-dark",
        window_opacity: 0.88,
        pane_opacity: 0.92,
        pane_radius: 10.0,
        pane_padding: 13.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.02,
            gamma: 1.0,
            saturation: 0.04,
            vibrance: 0.0,
            warmth: 0.04,
        },
    },
    DesignSchema {
        id: "zen-monochrome",
        name: "Mono Ink Rail",
        tagline: "Solid ink rail & razor-sharp corners",
        layout: LayoutMode::Rail,
        rail_side: RailSide::Left,
        material: WindowMaterial::Solid,
        appearance: AppearanceMode::Dark,
        theme_id: "mono-ink",
        window_opacity: 1.0,
        pane_opacity: 1.0,
        pane_radius: 0.0,
        pane_padding: 12.0,
        density: UiDensity::Compact,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.06,
            gamma: 1.0,
            saturation: -0.05,
            vibrance: 0.0,
            warmth: 0.0,
        },
    },
    DesignSchema {
        id: "editorial-paper",
        name: "Editorial Paper",
        tagline: "Crisp daylight Studio workspace on warm white paper",
        layout: LayoutMode::Studio,
        rail_side: RailSide::Left,
        material: WindowMaterial::Solid,
        appearance: AppearanceMode::Light,
        theme_id: "alabaster-paper",
        window_opacity: 1.0,
        pane_opacity: 1.0,
        pane_radius: 10.0,
        pane_padding: 14.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.02,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            warmth: 0.0,
        },
    },
    DesignSchema {
        id: "tmux-focus",
        name: "Tmux Focus",
        tagline: "26px monochrome statusline & razor-sharp ink",
        layout: LayoutMode::Focus,
        rail_side: RailSide::Left,
        material: WindowMaterial::Solid,
        appearance: AppearanceMode::Dark,
        theme_id: "mono-ink",
        window_opacity: 1.0,
        pane_opacity: 1.0,
        pane_radius: 0.0,
        pane_padding: 12.0,
        density: UiDensity::Compact,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.05,
            gamma: 1.0,
            saturation: -0.05,
            vibrance: 0.0,
            warmth: 0.0,
        },
    },
    DesignSchema {
        id: "right-rail",
        name: "Right Rail",
        tagline: "Flush-left terminal with translucent right rail",
        layout: LayoutMode::Rail,
        rail_side: RailSide::Right,
        material: WindowMaterial::LiquidGlass,
        appearance: AppearanceMode::Dark,
        theme_id: "graphite-velvet",
        window_opacity: 0.82,
        pane_opacity: 0.90,
        pane_radius: 9.0,
        pane_padding: 12.0,
        density: UiDensity::Comfortable,
        adjustments: ColorAdjustments {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            warmth: 0.0,
        },
    },
];

pub fn theme_pack_by_id(id: &str) -> &'static ThemePack {
    THEME_PACKS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&THEME_PACKS[0])
}

#[inline]
pub fn rgb_hex(rgb: u32) -> Hsla {
    Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

pub fn adjust_hsla(color: Hsla, adj: &ColorAdjustments) -> Hsla {
    if adj.is_default() || color.a <= 0.001 {
        return color;
    }
    let rgba: Rgba = color.into();
    let mut r = rgba.r.clamp(0.0, 1.0);
    let mut g = rgba.g.clamp(0.0, 1.0);
    let mut b = rgba.b.clamp(0.0, 1.0);

    if (adj.gamma - 1.0).abs() > 0.005 {
        let inv_g = 1.0 / adj.gamma.clamp(0.70, 1.40);
        r = r.powf(inv_g);
        g = g.powf(inv_g);
        b = b.powf(inv_g);
    }

    let contrast_mult = (1.0 + adj.contrast).clamp(0.5, 1.8);
    let bright = adj.brightness * 0.55;
    r = ((r - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    g = ((g - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    b = ((b - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);

    if adj.warmth.abs() > 0.001 {
        let w = adj.warmth * 0.22;
        r = (r + w).clamp(0.0, 1.0);
        g = (g + w * 0.25).clamp(0.0, 1.0);
        b = (b - w).clamp(0.0, 1.0);
    }

    if adj.saturation.abs() > 0.001 || adj.vibrance.abs() > 0.001 {
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let sat = (1.0 + adj.saturation + adj.vibrance * (1.0 - chroma)).clamp(0.0, 2.2);
        r = (luma + (r - luma) * sat).clamp(0.0, 1.0);
        g = (luma + (g - luma) * sat).clamp(0.0, 1.0);
        b = (luma + (b - luma) * sat).clamp(0.0, 1.0);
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

/// Syncs TermEmu's active settings, color scheme, material, and 6-slider adjustments
/// into `gpui_kit::component::Theme` so every component reads coherent semantic tokens.
pub fn sync_kit_theme(settings: &AppSettings, cx: &mut App) {
    set_app_zoom_atomic(settings.app_zoom);
    cx.set_reduce_motion(settings.reduce_motion);

    let mode = match settings.appearance_mode {
        AppearanceMode::Dark => ThemeMode::Dark,
        AppearanceMode::Light => ThemeMode::Light,
    };
    if cx.theme().mode != mode {
        KitTheme::change(mode, None, cx);
    }

    let pack = theme_pack_by_id(&settings.theme_id);
    let adj = &settings.color_adjustments;
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let zoom = settings.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM);
    let contrast = if settings.chrome_contrast.is_finite() {
        settings
            .chrome_contrast
            .clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST)
    } else {
        DEFAULT_CHROME_CONTRAST
    };

    let pack_matches_mode = pack.appearance == settings.appearance_mode;
    let base_bg = if pack_matches_mode {
        rgb_hex(pack.term_bg)
    } else if is_dark {
        rgb_hex(0x0D0F13)
    } else {
        rgb_hex(0xF6F7F9)
    };
    let base_fg = if pack_matches_mode {
        rgb_hex(pack.term_fg)
    } else if is_dark {
        rgb_hex(0xE6EAF0)
    } else {
        rgb_hex(0x181B20)
    };

    let primary_raw = match settings.accent_preset.swatch_rgb() {
        Some(custom) => {
            if settings.accent_preset == AccentPreset::Mono && !is_dark {
                rgb_hex(0x272B33)
            } else {
                rgb_hex(custom)
            }
        }
        None => {
            if pack_matches_mode {
                rgb_hex(pack.accent_rgb())
            } else if is_dark {
                rgb_hex(0x6B93D6)
            } else {
                rgb_hex(0x2563EB)
            }
        }
    };

    let bg = adjust_hsla(base_bg, adj);
    let fg = adjust_hsla(base_fg, adj);
    let primary = adjust_hsla(primary_raw, adj);
    let primary_fg = legible_on(primary, rgb_hex(0x0B0D10), rgb_hex(0xF8FAFC));

    // Derive sidebar & dialog surfaces directly from the active palette's true `base_bg`
    // so warm/plum/indigo/emerald/cream themes keep their distinct character everywhere.
    let sidebar_bg = adjust_hsla(
        if is_dark {
            mix_hsla(base_bg, Hsla::white(), (0.048 * contrast).clamp(0.025, 0.11))
        } else {
            mix_hsla(base_bg, Hsla::black(), (0.042 * contrast).clamp(0.02, 0.09))
        },
        adj,
    );
    let popover_bg = adjust_hsla(
        if is_dark {
            mix_hsla(base_bg, Hsla::white(), (0.072 * contrast).clamp(0.04, 0.14))
        } else {
            mix_hsla(base_bg, Hsla::white(), 0.68)
        },
        adj,
    );
    let muted_bg = if is_dark {
        Hsla::white().opacity((0.06 * contrast).clamp(0.035, 0.11))
    } else {
        Hsla::black().opacity((0.048 * contrast).clamp(0.03, 0.095))
    };
    let border = if is_dark {
        Hsla::white().opacity((0.095 * contrast).clamp(0.055, 0.18))
    } else {
        Hsla::black().opacity((0.095 * contrast).clamp(0.055, 0.18))
    };
    let muted_fg = mix_hsla(fg, bg, 0.42);
    let success = adjust_hsla(rgb_hex(if is_dark { 0x67C893 } else { 0x1E824C }), adj);
    let warning = adjust_hsla(rgb_hex(if is_dark { 0xDDBB76 } else { 0xB8730B }), adj);
    let danger = adjust_hsla(rgb_hex(if is_dark { 0xE57A83 } else { 0xC9372C }), adj);
    let hover = if is_dark {
        Hsla::white().opacity(0.07)
    } else {
        Hsla::black().opacity(0.055)
    };
    let active = if is_dark {
        Hsla::white().opacity(0.11)
    } else {
        Hsla::black().opacity(0.085)
    };

    KitTheme::update(cx, |theme| {
        theme.font_family = SharedString::from(UI_FONT_SANS);
        theme.mono_font_family = SharedString::from(UI_FONT_MONO);
        theme.font_size = gpui_kit::px(13.0 * zoom);
        theme.mono_font_size = gpui_kit::px(settings.font_size * zoom);
        theme.radius = gpui_kit::px((settings.pane_radius * 0.78).clamp(2.0, 10.0) * zoom);
        theme.radius_lg = gpui_kit::px(settings.pane_radius.clamp(4.0, 16.0) * zoom);
        theme.focus_ring = false;
        theme.shadow = false;

        let c = &mut theme.colors;
        let is_translucent = !matches!(settings.window_material, WindowMaterial::Solid);

        // Make gpui-component's Root surface transparent when Glass or Clear is active so
        // macOS WindowBackgroundAppearance::Blurred / Transparent shows directly through
        // our frosted Rail and smoked-glass Pane layers instead of hitting an opaque wall.
        let root_bg =
            if is_translucent && (settings.window_opacity < 0.995 || settings.pane_opacity < 0.995) {
                gpui_kit::transparent_black()
            } else {
                bg
            };

        c.background = root_bg;
        c.foreground = fg;
        c.sidebar = sidebar_bg;
        c.sidebar_foreground = fg;
        c.sidebar_border = border;
        c.sidebar_accent = active;
        c.sidebar_accent_foreground = fg;
        c.popover = popover_bg;
        c.popover_foreground = fg;
        c.group_box = muted_bg;
        c.group_box_foreground = fg;
        c.muted = muted_bg;
        c.muted_foreground = muted_fg;
        c.border = border;
        c.input = border;
        c.ring = primary.opacity(0.55);
        c.primary = primary;
        c.primary_hover = primary.opacity(0.90);
        c.primary_active = primary.opacity(0.82);
        c.primary_foreground = primary_fg;
        c.link = if is_dark {
            mix_hsla(primary, rgb_hex(0x60A5FA), 0.35)
        } else {
            mix_hsla(primary, rgb_hex(0x1D4ED8), 0.35)
        };
        c.link_hover = if is_dark {
            mix_hsla(c.link, Hsla::white(), 0.22)
        } else {
            mix_hsla(c.link, Hsla::black(), 0.18)
        };
        c.link_active = c.link_hover;
        c.secondary = hover;
        c.secondary_hover = active;
        c.secondary_active = active;
        c.secondary_foreground = fg;
        c.accent = hover;
        c.accent_foreground = fg;
        c.button = hover;
        c.button_hover = active;
        c.button_active = active;
        c.button_foreground = fg;
        c.button_primary = primary;
        c.button_primary_hover = primary.opacity(0.90);
        c.button_primary_active = primary.opacity(0.82);
        c.button_primary_foreground = primary_fg;
        c.button_secondary = hover;
        c.button_secondary_hover = active;
        c.button_secondary_active = active;
        c.button_secondary_foreground = fg;
        c.slider_bar = primary;
        c.slider_thumb = if is_dark { rgb_hex(0xF1F4F8) } else { rgb_hex(0xFFFFFF) };
        c.switch = if is_dark {
            Hsla::white().opacity(0.16)
        } else {
            Hsla::black().opacity(0.16)
        };
        c.switch_thumb = rgb_hex(0xFFFFFF);
        c.selection = primary.opacity(0.28);
        c.caret = adjust_hsla(rgb_hex(pack.cursor_rgb), adj);
        c.list = gpui_kit::transparent_black();
        c.list_hover = hover;
        c.list_active = active;
        c.list_active_border = border;
        c.success = success;
        c.warning = warning;
        c.danger = danger;
        c.danger_foreground = rgb_hex(0xFFFFFF);
        c.overlay = Hsla::black().opacity(if is_dark { 0.48 } else { 0.24 });
        c.scrollbar = gpui_kit::transparent_black();
        c.scrollbar_thumb = if is_dark {
            Hsla::white().opacity(0.16)
        } else {
            Hsla::black().opacity(0.16)
        };
        c.scrollbar_thumb_hover = if is_dark {
            Hsla::white().opacity(0.30)
        } else {
            Hsla::black().opacity(0.30)
        };

        // Keep charts & built-in gpui-kit Code Editor colored directly from the
        // active ThemePack's ANSI palette + accent + color adjustments.
        let pack_matches = pack.appearance == settings.appearance_mode;
        let ansi = |idx: usize| adjust_hsla(rgb_hex(pack.ansi[idx]), adj);
        c.chart_1 = primary;
        c.chart_2 = ansi(6);
        c.chart_3 = ansi(2);
        c.chart_4 = ansi(3);
        c.chart_5 = ansi(5);
        c.chart_bullish = ansi(2);
        c.chart_bearish = ansi(1);
        c.chart_grid = if is_dark {
            Hsla::white().opacity(0.10)
        } else {
            Hsla::black().opacity(0.10)
        };
        let editor_fg = if pack_matches { ansi(7).opacity(1.0) } else { fg };
        let editor_fg = if pack_matches {
            adjust_hsla(rgb_hex(pack.term_fg), adj)
        } else {
            editor_fg
        };
        let c_comment = mix_hsla(editor_fg, base_bg, 0.50);
        let c_line_num = mix_hsla(editor_fg, base_bg, 0.58);
        let c_gutter = if is_dark {
            Hsla::black().opacity(0.14)
        } else {
            Hsla::black().opacity(0.03)
        };
        let c_active_line = if is_dark {
            Hsla::white().opacity(0.035)
        } else {
            Hsla::black().opacity(0.025)
        };
        let hex = |c: Hsla| -> String {
            let r: Rgba = c.into();
            let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            format!("#{:02x}{:02x}{:02x}{:02x}", b(r.r), b(r.g), b(r.b), b(r.a))
        };
        let hl_json = serde_json::json!({
            "name": pack.name,
            "appearance": if is_dark { "dark" } else { "light" },
            "style": {
                "editor.background": "#00000000",
                "editor.foreground": hex(editor_fg),
                "editor.active_line.background": hex(c_active_line),
                "editor.gutter.background": hex(c_gutter),
                "editor.line_number": hex(c_line_num),
                "editor.active_line_number": hex(editor_fg),
                "error": hex(danger),
                "warning": hex(warning),
                "info": hex(ansi(4)),
                "hint": hex(c_comment),
                "syntax": {
                    "comment": { "color": hex(c_comment), "font_style": "italic" },
                    "comment.doc": { "color": hex(c_comment), "font_style": "italic" },
                    "string": { "color": hex(ansi(2)) },
                    "string.escape": { "color": hex(ansi(6)) },
                    "string.regex": { "color": hex(ansi(1)) },
                    "keyword": { "color": hex(ansi(5)) },
                    "type": { "color": hex(ansi(6)) },
                    "constructor": { "color": hex(ansi(6)) },
                    "enum": { "color": hex(ansi(6)) },
                    "function": { "color": hex(ansi(4)) },
                    "number": { "color": hex(ansi(3)) },
                    "boolean": { "color": hex(ansi(3)) },
                    "constant": { "color": hex(ansi(3)) },
                    "attribute": { "color": hex(ansi(1)) },
                    "preproc": { "color": hex(ansi(1)) },
                    "property": { "color": hex(ansi(6)) },
                    "label": { "color": hex(ansi(6)) },
                    "title": { "color": hex(ansi(4)), "font_weight": 600 },
                    "operator": { "color": hex(mix_hsla(editor_fg, ansi(5), 0.35)) },
                    "punctuation": { "color": hex(mix_hsla(editor_fg, base_bg, 0.25)) },
                    "punctuation.bracket": { "color": hex(mix_hsla(editor_fg, base_bg, 0.20)) },
                    "punctuation.delimiter": { "color": hex(mix_hsla(editor_fg, base_bg, 0.28)) },
                    "variable": { "color": hex(editor_fg) },
                    "variable.special": { "color": hex(ansi(1)) }
                }
            }
        });
        if let Ok(parsed) = serde_json::from_value::<HighlightTheme>(hl_json) {
            theme.highlight_theme = std::sync::Arc::new(parsed);
        }
    });
}

#[derive(Debug, Clone)]
pub struct ThemeTokens {
    pub window_bg: Hsla,
    pub rail_bg: Hsla,
    pub pill_bg: Hsla,
    pub pill_border: Hsla,
    pub taskbar_bg: Hsla,
    pub taskbar_border: Hsla,
    pub pane_bg: Hsla,
    pub pane_header_bg: Hsla,
    pub pane_border: Hsla,
    pub surface_dialog: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub accent: Hsla,
    pub term_fg: Hsla,
    pub term_bg: Hsla,
    pub cursor_color: Hsla,
    pub selection_bg: Hsla,
    pub search_match_bg: Hsla,
    pub search_active_bg: Hsla,
    pub ansi_palette: [Hsla; 16],
    pub bold_is_bright: bool,
    pub unfocused_pane_opacity: f32,
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height_multiplier: f32,
    pub pane_padding: Pixels,
    pub pane_padding_y: Pixels,
    pub pane_margin: Pixels,
    pub pane_radius: Pixels,
    pub row_height: Pixels,
    pub ui_sans: SharedString,
    pub ui_mono: SharedString,
    pub is_dark: bool,
}

/// Maps user-facing Window/Pane opacity percentages (`0.20..=1.0`) smoothly and
/// monotonically to `(window_bg_alpha, rail_alpha, pane_alpha, pill_alpha)` with
/// no hidden multiplicative shrinkage or cliff jump at 99%.
pub fn compute_surface_alphas(
    material: WindowMaterial,
    window_opacity: f32,
    pane_opacity: f32,
) -> (f32, f32, f32, f32) {
    match material {
        WindowMaterial::Solid => (1.0, 1.0, 1.0, 1.0),
        // Zero double-layer compositing: window_bg stays transparent while translucent so
        // rail_bg and pane_bg reflect the exact percentage the user selected over macOS
        // WindowBackgroundAppearance::Blurred / Transparent.
        WindowMaterial::LiquidGlass => {
            let w = window_opacity.clamp(0.20, 1.0);
            let p = pane_opacity.clamp(0.20, 1.0);
            (
                0.0,
                w,
                p,
                (0.72 + 0.28 * w).clamp(0.72, 1.0),
            )
        }
        WindowMaterial::Clear => {
            let w = window_opacity.clamp(0.20, 1.0);
            let p = pane_opacity.clamp(0.20, 1.0);
            (
                0.0,
                w,
                p,
                (0.75 + 0.25 * w).clamp(0.75, 1.0),
            )
        }
    }
}

impl ThemeTokens {
    pub fn from_settings(settings: &AppSettings, cx: &App) -> Self {
        let kt = cx.theme();
        let pack = theme_pack_by_id(&settings.theme_id);
        let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
        let zoom = settings.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM);

        let (win_alpha, rail_alpha, pane_alpha, pill_alpha) = compute_surface_alphas(
            settings.window_material,
            settings.window_opacity,
            settings.pane_opacity,
        );

        let pack_matches_mode = pack.appearance == settings.appearance_mode;
        let mut ansi_palette = [Hsla::transparent_black(); 16];
        for (i, &hex) in pack.ansi.iter().enumerate() {
            ansi_palette[i] = adjust_hsla(rgb_hex(hex), &settings.color_adjustments);
        }

        let term_fg = if pack_matches_mode {
            adjust_hsla(rgb_hex(pack.term_fg), &settings.color_adjustments)
        } else {
            kt.foreground
        };
        let term_bg_base = if pack_matches_mode {
            adjust_hsla(rgb_hex(pack.term_bg), &settings.color_adjustments)
        } else {
            kt.background
        };
        let cursor_color = adjust_hsla(rgb_hex(pack.cursor_rgb), &settings.color_adjustments);
        let selection_bg =
            adjust_hsla(rgb_hex(pack.selection_rgb), &settings.color_adjustments).opacity(0.30);

        let row_height = match settings.ui_density {
            UiDensity::Compact => gpui_kit::px(24.0 * zoom),
            UiDensity::Comfortable => gpui_kit::px(28.0 * zoom),
            UiDensity::Spacious => gpui_kit::px(32.0 * zoom),
        };

        let font_family = {
            let trimmed = settings.font_family.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Geist Mono") {
                SharedString::from(UI_FONT_MONO)
            } else {
                SharedString::from(trimmed.to_string())
            }
        };

        let contrast = if settings.chrome_contrast.is_finite() {
            settings
                .chrome_contrast
                .clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST)
        } else {
            DEFAULT_CHROME_CONTRAST
        };
        let border_subtle = if is_dark {
            Hsla::white().opacity((0.08 * contrast).clamp(0.045, 0.16))
        } else {
            Hsla::black().opacity((0.08 * contrast).clamp(0.045, 0.16))
        };
        let border_strong = if is_dark {
            Hsla::white().opacity((0.155 * contrast).clamp(0.09, 0.28))
        } else {
            Hsla::black().opacity((0.16 * contrast).clamp(0.09, 0.28))
        };
        let hover_bg = if is_dark {
            Hsla::white().opacity(0.065)
        } else {
            Hsla::black().opacity(0.05)
        };
        let active_bg = if is_dark {
            Hsla::white().opacity(0.105)
        } else {
            Hsla::black().opacity(0.08)
        };

        Self {
            window_bg: if settings.window_material == WindowMaterial::Solid
                || (settings.window_opacity >= 0.995 && settings.pane_opacity >= 0.995)
            {
                term_bg_base
            } else if win_alpha <= 0.001 {
                gpui_kit::transparent_black()
            } else {
                kt.sidebar.opacity(win_alpha)
            },
            rail_bg: if settings.window_material == WindowMaterial::Solid {
                kt.sidebar
            } else if settings.window_material == WindowMaterial::LiquidGlass {
                // Keep dark LiquidGlass grounded to the theme's dark tone (never
                // washed out with white) so sidebar labels stay high-contrast even
                // when floating above bright white windows or light wallpaper.
                let tint = if is_dark {
                    mix_hsla(kt.sidebar, term_bg_base, 0.35)
                } else {
                    mix_hsla(kt.sidebar, Hsla::white(), 0.22)
                };
                tint.opacity(rail_alpha)
            } else {
                let tint = if is_dark {
                    mix_hsla(kt.sidebar, term_bg_base, 0.25)
                } else {
                    kt.sidebar
                };
                tint.opacity(rail_alpha)
            },
            pill_bg: {
                let pill_tint = if is_dark {
                    mix_hsla(term_bg_base, Hsla::white(), 0.08)
                } else {
                    mix_hsla(term_bg_base, Hsla::white(), 0.72)
                };
                pill_tint.opacity(pill_alpha)
            },
            pill_border: border_strong,
            // Grounded Windows 11-style Mica/Acrylic taskbar surface — visibly denser
            // and more structured than Float's airy translucent top glass island.
            taskbar_bg: {
                let w = settings.window_opacity.clamp(0.20, 1.0);
                let base = if is_dark {
                    mix_hsla(term_bg_base, Hsla::black(), 0.28)
                } else {
                    mix_hsla(term_bg_base, Hsla::white(), 0.56)
                };
                let alpha = if settings.window_material == WindowMaterial::Solid {
                    1.0
                } else if is_dark {
                    (0.70 + 0.30 * w).clamp(0.74, 1.0)
                } else {
                    (0.74 + 0.26 * w).clamp(0.78, 1.0)
                };
                base.opacity(alpha)
            },
            taskbar_border: if is_dark {
                Hsla::white().opacity(0.11)
            } else {
                Hsla::black().opacity(0.12)
            },
            pane_bg: term_bg_base.opacity(pane_alpha),
            pane_header_bg: if settings.window_material == WindowMaterial::Solid {
                mix_hsla(term_bg_base, kt.sidebar, 0.32)
            } else if is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            },
            pane_border: border_subtle,
            surface_dialog: kt.popover.opacity(if settings.window_material == WindowMaterial::Solid {
                1.0
            } else {
                0.97
            }),
            border_subtle,
            border_strong,
            hover_bg,
            active_bg,
            text: kt.foreground,
            text_muted: mix_hsla(kt.foreground, term_bg_base, 0.34),
            text_faint: mix_hsla(kt.foreground, term_bg_base, 0.52),
            accent: kt.primary,
            term_fg,
            term_bg: term_bg_base,
            cursor_color,
            selection_bg,
            search_match_bg: kt.warning.opacity(0.28),
            search_active_bg: kt.warning.opacity(0.68),
            ansi_palette,
            bold_is_bright: settings.bold_is_bright,
            unfocused_pane_opacity: settings.unfocused_pane_opacity,
            font_family,
            font_size: gpui_kit::px(settings.font_size * zoom),
            line_height_multiplier: settings.line_height_multiplier,
            pane_padding: gpui_kit::px(settings.pane_padding * zoom),
            pane_padding_y: gpui_kit::px(settings.pane_padding_y * zoom),
            pane_margin: gpui_kit::px(settings.pane_margin * zoom),
            pane_radius: gpui_kit::px(settings.pane_radius * zoom),
            row_height,
            ui_sans: SharedString::from(UI_FONT_SANS),
            ui_mono: SharedString::from(UI_FONT_MONO),
            is_dark,
        }
    }

    /// 6 harmonious, theme-derived series colors for inline charts and diagrams,
    /// adapting automatically across all 26 TermEmu themes and light/dark modes.
    pub fn chart_palette(&self) -> [Hsla; 6] {
        // Pick distinct hues from the active theme's accent and ANSI palette:
        // [accent, cyan, green, amber/yellow, magenta/violet, coral/red].
        let tune = |c: Hsla| -> Hsla {
            if self.is_dark {
                Hsla {
                    h: c.h,
                    s: c.s.clamp(0.32, 0.86),
                    l: c.l.clamp(0.56, 0.74),
                    a: 1.0,
                }
            } else {
                Hsla {
                    h: c.h,
                    s: c.s.clamp(0.38, 0.85),
                    l: c.l.clamp(0.34, 0.50),
                    a: 1.0,
                }
            }
        };
        [
            tune(self.accent),
            tune(self.ansi_palette[6]),
            tune(self.ansi_palette[2]),
            tune(self.ansi_palette[3]),
            tune(self.ansi_palette[5]),
            tune(self.ansi_palette[1]),
        ]
    }

    pub fn resolve_color(&self, color: Color, flags: Flags, is_fg: bool) -> Option<Hsla> {
        match color {
            Color::Named(named) => match named {
                NamedColor::Foreground | NamedColor::BrightForeground => Some(self.term_fg),
                NamedColor::DimForeground => Some(self.term_fg.opacity(0.68)),
                NamedColor::Background => {
                    if is_fg {
                        Some(self.term_bg)
                    } else {
                        None
                    }
                }
                NamedColor::Cursor => Some(self.cursor_color),
                other => {
                    let mut idx = other as usize;
                    if is_fg && self.bold_is_bright && flags.contains(Flags::BOLD) && idx < 8 {
                        idx += 8;
                    }
                    let c = self.ansi_palette[idx.min(15)];
                    if flags.contains(Flags::DIM) {
                        Some(c.opacity(0.68))
                    } else {
                        Some(c)
                    }
                }
            },
            Color::Indexed(idx) => {
                let c = self.indexed_color(idx);
                if flags.contains(Flags::DIM) {
                    Some(c.opacity(0.68))
                } else {
                    Some(c)
                }
            }
            Color::Spec(rgb) => {
                let c: Hsla = Rgba {
                    r: rgb.r as f32 / 255.0,
                    g: rgb.g as f32 / 255.0,
                    b: rgb.b as f32 / 255.0,
                    a: 1.0,
                }
                .into();
                Some(if flags.contains(Flags::DIM) {
                    c.opacity(0.68)
                } else {
                    c
                })
            }
        }
    }

    fn indexed_color(&self, idx: u8) -> Hsla {
        if (idx as usize) < 16 {
            return self.ansi_palette[idx as usize];
        }
        if idx >= 232 {
            let v = (8 + (idx - 232) as u16 * 10) as f32 / 255.0;
            return Rgba {
                r: v,
                g: v,
                b: v,
                a: 1.0,
            }
            .into();
        }
        let n = idx - 16;
        let r = n / 36;
        let g = (n % 36) / 6;
        let b = n % 6;
        let ch = |v: u8| if v == 0 { 0.0 } else { (55 + v as u16 * 40) as f32 / 255.0 };
        Rgba {
            r: ch(r),
            g: ch(g),
            b: ch(b),
            a: 1.0,
        }
        .into()
    }
}

pub struct AppThemeState {
    pub settings: AppSettings,
    pub tokens: ThemeTokens,
}

impl Global for AppThemeState {}

impl AppThemeState {
    pub fn new(settings: AppSettings, cx: &App) -> Self {
        let tokens = ThemeTokens::from_settings(&settings, cx);
        Self { settings, tokens }
    }

    pub fn set_state(&mut self, settings: AppSettings, tokens: ThemeTokens) {
        self.settings = settings;
        self.tokens = tokens;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_alphas_match_slider_percentages_monotonically_without_cliffs() {
        for mat in [WindowMaterial::LiquidGlass, WindowMaterial::Clear] {
            let (win_80, rail_80, pane_80, pill_80) = compute_surface_alphas(mat, 0.80, 0.85);
            assert_eq!(win_80, 0.0);
            assert!((rail_80 - 0.80).abs() < 1e-5);
            assert!((pane_80 - 0.85).abs() < 1e-5);
            assert!(pill_80 >= 0.80 && pill_80 <= 1.0);

            let (_, rail_98, pane_98, _) = compute_surface_alphas(mat, 0.98, 0.98);
            let (_, rail_99, pane_99, _) = compute_surface_alphas(mat, 0.99, 0.99);
            let (_, rail_100, pane_100, _) = compute_surface_alphas(mat, 1.0, 1.0);
            assert!((rail_99 - rail_98 - 0.01).abs() < 1e-5);
            assert!((pane_99 - pane_98 - 0.01).abs() < 1e-5);
            assert!((rail_100 - 1.0).abs() < 1e-5);
            assert!((pane_100 - 1.0).abs() < 1e-5);
        }

        assert_eq!(
            compute_surface_alphas(WindowMaterial::Solid, 0.4, 0.5),
            (1.0, 1.0, 1.0, 1.0)
        );
    }
}
