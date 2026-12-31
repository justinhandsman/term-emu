use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use anyhow::Context as _;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{ActiveTheme as _, Theme as KitTheme, ThemeMode};
use gpui_kit::{
    App, BoxShadow, FontFallbacks, Global, Hsla, Image, ImageFormat, Pixels, RenderImage, Rgba,
    SharedString, SvgRenderer, WindowAppearance, point,
};
use parking_lot::RwLock;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use term_core::{
    AccentPreset, AppSettings, AppearanceMode, ColorAdjustments, DEFAULT_APP_ZOOM,
    DEFAULT_CHROME_CONTRAST, LayoutMode, MAX_APP_ZOOM, MAX_CHROME_CONTRAST, MIN_APP_ZOOM,
    MIN_CHROME_CONTRAST, PromptThemeAccents, RailSide, TerminalQueryPalette, UiDensity,
    WindowMaterial,
};

pub const UI_FONT_SANS: &str = ".SystemUIFont";
pub const UI_FONT_MONO: &str = "Menlo";

static APP_ZOOM_BITS: AtomicU32 = AtomicU32::new(DEFAULT_APP_ZOOM.to_bits());
static SYSTEM_FONT_NAMES: LazyLock<RwLock<Arc<Vec<String>>>> =
    LazyLock::new(|| RwLock::new(Arc::new(Vec::new())));
static NERD_FONT_FALLBACKS: LazyLock<RwLock<Option<FontFallbacks>>> =
    LazyLock::new(|| RwLock::new(None));

/// Populates the process-wide system font family cache once during app startup.
pub fn init_system_font_cache(cx: &App) {
    if !SYSTEM_FONT_NAMES.read().is_empty() {
        return;
    }
    refresh_system_font_cache(cx);
}

/// Reloads installed system font families (e.g., after installing a font via Homebrew or Font Book).
pub fn refresh_system_font_cache(cx: &App) {
    let mut all = cx.text_system().all_font_names();
    all.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
    all.dedup();
    let fallbacks = detected_nerd_font_fallbacks_in(&all);
    *SYSTEM_FONT_NAMES.write() = Arc::new(all);
    *NERD_FONT_FALLBACKS.write() = fallbacks;
}

/// Returns the cached list of installed system font family names.
pub fn cached_system_font_names() -> Arc<Vec<String>> {
    Arc::clone(&SYSTEM_FONT_NAMES.read())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontPickerFilter {
    #[default]
    Monospace,
    AllInstalled,
}

#[derive(Debug, Clone, Copy)]
pub struct CuratedFontSpec {
    pub family: &'static str,
    pub note: &'static str,
    pub brew_cask: Option<&'static str>,
}

/// Rich catalog of monospace, ligature, Nerd Font, and Apple system coding fonts.
pub const CURATED_CODING_FONTS: &[CuratedFontSpec] = &[
    // Apple built-ins
    CuratedFontSpec { family: "SF Mono", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "Menlo", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "Monaco", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "PT Mono", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "Andale Mono", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "Courier New", note: "Apple built-in", brew_cask: None },
    CuratedFontSpec { family: "Courier", note: "Apple built-in", brew_cask: None },
    // Popular modern & ligature coding fonts
    CuratedFontSpec { family: "Geist Mono", note: "Vercel · crisp", brew_cask: Some("font-geist-mono") },
    CuratedFontSpec { family: "JetBrains Mono", note: "Ligatures", brew_cask: Some("font-jetbrains-mono") },
    CuratedFontSpec { family: "Fira Code", note: "Ligatures", brew_cask: Some("font-fira-code") },
    CuratedFontSpec { family: "Cascadia Code", note: "Microsoft · ligatures", brew_cask: Some("font-cascadia-code") },
    CuratedFontSpec { family: "Cascadia Mono", note: "Microsoft · clean", brew_cask: Some("font-cascadia-mono") },
    CuratedFontSpec { family: "Iosevka", note: "Compact · ligatures", brew_cask: Some("font-iosevka") },
    CuratedFontSpec { family: "IBM Plex Mono", note: "Editorial mono", brew_cask: Some("font-ibm-plex-mono") },
    CuratedFontSpec { family: "Source Code Pro", note: "Adobe · balanced", brew_cask: Some("font-source-code-pro") },
    CuratedFontSpec { family: "Hack", note: "High legibility", brew_cask: Some("font-hack") },
    CuratedFontSpec { family: "Monaspace Neon", note: "GitHub · neo-grotesque", brew_cask: Some("font-monaspace") },
    CuratedFontSpec { family: "Monaspace Argon", note: "GitHub · humanist", brew_cask: Some("font-monaspace") },
    CuratedFontSpec { family: "Monaspace Xenon", note: "GitHub · slab serif", brew_cask: Some("font-monaspace") },
    CuratedFontSpec { family: "Monaspace Radon", note: "GitHub · handwriting", brew_cask: Some("font-monaspace") },
    CuratedFontSpec { family: "Monaspace Krypton", note: "GitHub · mechanical", brew_cask: Some("font-monaspace") },
    CuratedFontSpec { family: "Maple Mono", note: "Rounded · ligatures", brew_cask: Some("font-maple-mono") },
    CuratedFontSpec { family: "Commit Mono", note: "Neutral · smart kerning", brew_cask: Some("font-commit-mono") },
    CuratedFontSpec { family: "Victor Mono", note: "Cursive italics", brew_cask: Some("font-victor-mono") },
    CuratedFontSpec { family: "Zed Mono", note: "Zed · Iosevka-based", brew_cask: Some("font-zed-mono") },
    CuratedFontSpec { family: "Berkeley Mono", note: "Commercial · retro-tech", brew_cask: None },
    CuratedFontSpec { family: "Intel One Mono", note: "Accessible · clear", brew_cask: Some("font-intel-one-mono") },
    CuratedFontSpec { family: "0xProto", note: "Crisp · code-first", brew_cask: Some("font-0xproto") },
    CuratedFontSpec { family: "Departure Mono", note: "Pixel · lo-fi", brew_cask: Some("font-departure-mono") },
    CuratedFontSpec { family: "Lilex", note: "IBM Plex · ligatures", brew_cask: Some("font-lilex") },
    CuratedFontSpec { family: "Martian Mono", note: "Dense · geometric", brew_cask: Some("font-martian-mono") },
    CuratedFontSpec { family: "Recursive", note: "Variable · expressive", brew_cask: Some("font-recursive-code") },
    CuratedFontSpec { family: "Inconsolata", note: "Classic humanist", brew_cask: Some("font-inconsolata") },
    CuratedFontSpec { family: "Roboto Mono", note: "Google · geometric", brew_cask: Some("font-roboto-mono") },
    CuratedFontSpec { family: "Space Mono", note: "Editorial geometric", brew_cask: Some("font-space-mono") },
    CuratedFontSpec { family: "Ubuntu Mono", note: "Compact · friendly", brew_cask: Some("font-ubuntu-mono") },
    CuratedFontSpec { family: "DejaVu Sans Mono", note: "Wide Unicode", brew_cask: Some("font-dejavu-sans-mono-nerd-font") },
    CuratedFontSpec { family: "Liberation Mono", note: "Classic Linux", brew_cask: Some("font-liberation") },
    CuratedFontSpec { family: "Noto Sans Mono", note: "Google · global", brew_cask: Some("font-noto-sans-mono") },
    CuratedFontSpec { family: "Anonymous Pro", note: "Classic coding", brew_cask: Some("font-anonymous-pro") },
    CuratedFontSpec { family: "Fantasque Sans Mono", note: "Playful · ligatures", brew_cask: Some("font-fantasque-sans-mono") },
    CuratedFontSpec { family: "Mononoki", note: "Soft · readable", brew_cask: Some("font-mononoki") },
    CuratedFontSpec { family: "JuliaMono", note: "Math & Unicode", brew_cask: Some("font-juliamono") },
    CuratedFontSpec { family: "DM Mono", note: "Clean geometric", brew_cask: Some("font-dm-mono") },
    CuratedFontSpec { family: "Fragment Mono", note: "Helvetica-inspired", brew_cask: Some("font-fragment-mono") },
    CuratedFontSpec { family: "Red Hat Mono", note: "Modern · open", brew_cask: Some("font-red-hat-mono") },
    CuratedFontSpec { family: "Azeret Mono", note: "Swiss brutalist", brew_cask: Some("font-azeret-mono") },
    CuratedFontSpec { family: "Chivo Mono", note: "Grotesque mono", brew_cask: Some("font-chivo-mono") },
    CuratedFontSpec { family: "Overpass Mono", note: "Highway gothic", brew_cask: Some("font-overpass-mono") },
    // Popular Nerd Fonts
    CuratedFontSpec { family: "MesloLGS NF", note: "Nerd Font · Powerlevel10k", brew_cask: Some("font-meslo-lg-nerd-font") },
    CuratedFontSpec { family: "JetBrainsMono Nerd Font", note: "Nerd Font · icons", brew_cask: Some("font-jetbrains-mono-nerd-font") },
    CuratedFontSpec { family: "FiraCode Nerd Font", note: "Nerd Font · ligatures", brew_cask: Some("font-fira-code-nerd-font") },
    CuratedFontSpec { family: "Hack Nerd Font", note: "Nerd Font · icons", brew_cask: Some("font-hack-nerd-font") },
    CuratedFontSpec { family: "CaskaydiaMono Nerd Font", note: "Nerd Font · Cascadia", brew_cask: Some("font-caskaydia-mono-nerd-font") },
    CuratedFontSpec { family: "Iosevka Nerd Font", note: "Nerd Font · compact", brew_cask: Some("font-iosevka-nerd-font") },
    CuratedFontSpec { family: "GeistMono Nerd Font", note: "Nerd Font · Geist", brew_cask: Some("font-geist-mono-nerd-font") },
    CuratedFontSpec { family: "BlexMono Nerd Font", note: "Nerd Font · IBM Plex", brew_cask: Some("font-blex-mono-nerd-font") },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontPickerEntry {
    pub family: String,
    pub note: String,
    pub installed: bool,
    pub brew_cask: Option<&'static str>,
}

/// Returns true if a system font family name should be shown to users (hides macOS
/// internal dot-prefixed aliases like `.Aqua Kana` or `.LastResort`).
pub fn is_user_visible_font_name(name: &str) -> bool {
    let t = name.trim();
    !t.is_empty() && !t.starts_with('.')
}

/// Heuristic identifying installed monospace, coding, and Nerd Font families.
pub fn is_likely_monospace_font(name: &str) -> bool {
    if !is_user_visible_font_name(name) {
        return false;
    }
    if CURATED_CODING_FONTS
        .iter()
        .any(|c| c.family.eq_ignore_ascii_case(name))
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "mono",
        "code",
        "nerd font",
        " nf",
        "nfm",
        "console",
        "courier",
        "menlo",
        "monaco",
        "iosevka",
        "inconsolata",
        "meslo",
        "hack",
        "fixed",
        "terminal",
        "typewriter",
        "pragmata",
        "berkeley",
        "monaspace",
        "fantasque",
        "mononoki",
        "hasklig",
        "hermit",
        "lilex",
        "profont",
        "terminus",
        "caskaydia",
        "blex",
        "saucecode",
        "shuretech",
        "0xproto",
        "departure",
        "dank",
        "operator",
        "ocr",
        "proggy",
        "agave",
        "gohu",
        "lekton",
        "pt mono",
        "andale",
    ];
    KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn find_installed_font_in<'a>(installed: &'a [String], name: &str) -> Option<&'a str> {
    installed
        .iter()
        .find(|f| f.eq_ignore_ascii_case(name))
        .map(String::as_str)
}

pub fn is_font_installed(name: &str) -> bool {
    let installed = cached_system_font_names();
    find_installed_font_in(&installed, name.trim()).is_some()
}

pub fn installed_visible_font_count() -> usize {
    let installed = cached_system_font_names();
    installed
        .iter()
        .filter(|f| is_user_visible_font_name(f))
        .count()
}

fn matches_font_query(family: &str, note: &str, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {}", family.to_ascii_lowercase(), note.to_ascii_lowercase());
    q.split_whitespace()
        .all(|tok| hay.contains(&tok.to_ascii_lowercase()))
}

pub fn font_picker_entries(filter: FontPickerFilter, query: &str) -> Vec<FontPickerEntry> {
    let installed = cached_system_font_names();
    font_picker_entries_in(&installed, filter, query)
}

fn font_picker_entries_in(
    installed: &[String],
    filter: FontPickerFilter,
    query: &str,
) -> Vec<FontPickerEntry> {
    let mut out: Vec<FontPickerEntry> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let push_if_new = |out: &mut Vec<FontPickerEntry>,
                       seen: &mut Vec<String>,
                       entry: FontPickerEntry| {
        let key = entry.family.to_ascii_lowercase();
        if !seen.contains(&key) {
            seen.push(key);
            if matches_font_query(&entry.family, &entry.note, query) {
                out.push(entry);
            }
        }
    };

    match filter {
        FontPickerFilter::Monospace => {
            // 1. Installed curated coding fonts first (preserving curated priority order).
            for spec in CURATED_CODING_FONTS {
                if let Some(actual) = find_installed_font_in(installed, spec.family) {
                    push_if_new(
                        &mut out,
                        &mut seen,
                        FontPickerEntry {
                            family: actual.to_string(),
                            note: spec.note.to_string(),
                            installed: true,
                            brew_cask: spec.brew_cask,
                        },
                    );
                }
            }
            // 2. Any other installed monospace / Nerd / coding fonts discovered on the machine.
            for fam in installed {
                if is_likely_monospace_font(fam) {
                    let note = if fam.to_ascii_lowercase().contains("nerd") {
                        "Installed · Nerd Font"
                    } else {
                        "Installed · Monospace"
                    };
                    push_if_new(
                        &mut out,
                        &mut seen,
                        FontPickerEntry {
                            family: fam.clone(),
                            note: note.to_string(),
                            installed: true,
                            brew_cask: None,
                        },
                    );
                }
            }
            // 3. Remaining popular coding fonts (available to install via Homebrew).
            for spec in CURATED_CODING_FONTS {
                if find_installed_font_in(installed, spec.family).is_none() {
                    push_if_new(
                        &mut out,
                        &mut seen,
                        FontPickerEntry {
                            family: spec.family.to_string(),
                            note: spec.note.to_string(),
                            installed: false,
                            brew_cask: spec.brew_cask,
                        },
                    );
                }
            }
        }
        FontPickerFilter::AllInstalled => {
            for fam in installed {
                if !is_user_visible_font_name(fam) {
                    continue;
                }
                let curated_note = CURATED_CODING_FONTS
                    .iter()
                    .find(|c| c.family.eq_ignore_ascii_case(fam))
                    .map(|c| c.note);
                let note = curated_note.unwrap_or_else(|| {
                    if is_likely_monospace_font(fam) {
                        "Monospace"
                    } else {
                        "System font"
                    }
                });
                push_if_new(
                    &mut out,
                    &mut seen,
                    FontPickerEntry {
                        family: fam.clone(),
                        note: note.to_string(),
                        installed: true,
                        brew_cask: None,
                    },
                );
            }
        }
    }

    out
}

fn resolve_mono_font_family_in(requested: &str, installed: &[String]) -> SharedString {
    let trimmed = requested.trim();
    if installed.is_empty() {
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Geist Mono") {
            return SharedString::from(UI_FONT_MONO);
        }
        return SharedString::from(trimmed.to_string());
    }
    if !trimmed.is_empty()
        && let Some(matched) = find_installed_font_in(installed, trimmed)
    {
        return SharedString::from(matched.to_string());
    }
    for fallback in ["SF Mono", "Menlo", "Monaco", "Courier New", "Courier"] {
        if let Some(matched) = find_installed_font_in(installed, fallback) {
            return SharedString::from(matched.to_string());
        }
    }
    SharedString::from(UI_FONT_MONO)
}

/// Resolves the requested monospace font family against installed system fonts,
/// honoring the requested font whenever installed (including Geist Mono) and
/// falling back cleanly to installed monospace faces (never proportional Helvetica).
pub fn resolve_mono_font_family(requested: &str) -> SharedString {
    let installed = cached_system_font_names();
    resolve_mono_font_family_in(requested, &installed)
}

fn detected_nerd_font_fallbacks_in(installed: &[String]) -> Option<FontFallbacks> {
    let mut list: Vec<String> = Vec::new();
    let mut push_unique = |name: &str| {
        if !list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            list.push(name.to_string());
        }
    };

    for preferred in ["Symbols Nerd Font Mono", "Symbols Nerd Font"] {
        if let Some(matched) = find_installed_font_in(installed, preferred) {
            push_unique(matched);
        }
    }
    for family in installed {
        let lower = family.to_ascii_lowercase();
        if lower.contains("nerd font mono") {
            push_unique(family);
        }
    }
    for family in installed {
        let lower = family.to_ascii_lowercase();
        if lower.contains("nerd font") {
            push_unique(family);
        }
    }
    if let Some(matched) = find_installed_font_in(installed, "Apple Symbols") {
        push_unique(matched);
    }

    if list.is_empty() {
        None
    } else {
        Some(FontFallbacks::from_fonts(list))
    }
}

/// Returns auto-detected Nerd Font / symbol fallback faces installed on this machine.
pub fn detected_nerd_font_fallbacks() -> Option<FontFallbacks> {
    if let Some(cached) = NERD_FONT_FALLBACKS.read().clone() {
        return Some(cached);
    }
    let installed = cached_system_font_names();
    detected_nerd_font_fallbacks_in(&installed)
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.1 relative luminance in `0.0..=1.0`.
pub fn relative_luminance(color: Hsla) -> f32 {
    let rgba: Rgba = color.into();
    0.2126 * srgb_to_linear(rgba.r)
        + 0.7152 * srgb_to_linear(rgba.g)
        + 0.0722 * srgb_to_linear(rgba.b)
}

/// WCAG 2.1 contrast ratio in `1.0..=21.0`.
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Nudges `fg` gently toward pure white or near-black only when needed so its
/// WCAG contrast ratio against `bg` meets at least `min_ratio`.
pub fn ensure_min_contrast(fg: Hsla, bg: Hsla, min_ratio: f32) -> Hsla {
    if contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    let white = rgb_hex(0xFFFFFF);
    let black = rgb_hex(0x0B0D10);
    let pole = if contrast_ratio(white, bg) >= contrast_ratio(black, bg) {
        white
    } else {
        black
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    let mut best = pole;
    for _ in 0..14 {
        let mid = 0.5 * (lo + hi);
        let cand = mix_hsla(fg, pole, mid);
        if contrast_ratio(cand, bg) >= min_ratio {
            best = cand;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best.opacity(fg.a)
}

#[inline]
fn hsla_to_rgb_u8(c: Hsla) -> (u8, u8, u8) {
    let r: Rgba = c.into();
    (
        (r.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (r.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (r.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

#[inline]
fn hsla_to_hex_u32(c: Hsla) -> u32 {
    let (r, g, b) = hsla_to_rgb_u8(c);
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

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

/// Calm native macOS elevation for floating glass pills, sheets, and trays.
pub fn floating_shadows(is_dark: bool) -> Vec<BoxShadow> {
    let (ambient_a, contact_a) = if is_dark {
        (0.28, 0.18)
    } else {
        (0.11, 0.06)
    };
    vec![
        BoxShadow {
            color: Hsla::black().opacity(ambient_a),
            offset: point(px(0.0), px(10.0)),
            blur_radius: px(28.0),
            spread_radius: px(-4.0),
            inset: false,
        },
        BoxShadow {
            color: Hsla::black().opacity(contact_a),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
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
    pub pane_margin: f32,
    pub pane_padding: f32,
    pub density: UiDensity,
    pub adjustments: ColorAdjustments,
}

impl DesignSchema {
    pub fn apply_to(&self, settings: &mut AppSettings) {
        settings.layout = self.layout;
        settings.rail_side = self.rail_side;
        settings.window_material = self.material;
        settings.appearance_mode = self.appearance;
        settings.theme_id = self.theme_id.to_string();
        match self.appearance {
            AppearanceMode::Light => {
                settings.theme_light = self.theme_id.to_string();
            }
            AppearanceMode::Dark | AppearanceMode::System => {
                settings.theme_dark = self.theme_id.to_string();
            }
        }
        settings.follow_omp_theme = false;
        settings.accent_preset = AccentPreset::ThemeDefault;
        settings.chrome_contrast = DEFAULT_CHROME_CONTRAST;
        settings.window_opacity = self.window_opacity;
        settings.pane_opacity = self.pane_opacity;
        settings.pane_radius = self.pane_radius;
        settings.pane_margin = self.pane_margin;
        settings.pane_padding = self.pane_padding;
        settings.pane_padding_y = self.pane_padding;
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
        pane_margin: 6.0,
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
        pane_margin: 0.0,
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
        pane_margin: 6.0,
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
        pane_margin: 0.0,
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
        pane_margin: 0.0,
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
        pane_margin: 6.0,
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
        pane_margin: 6.0,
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
        pane_margin: 0.0,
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
        pane_margin: 0.0,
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
        pane_margin: 6.0,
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
        pane_margin: 0.0,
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
        pane_margin: 6.0,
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

pub fn design_schema_by_id(id: &str) -> Option<&'static DesignSchema> {
    DESIGN_SCHEMAS.iter().find(|s| s.id == id)
}

/// Truthfully computes the currently matching Design Schema preset from live settings
/// so the active preset indicator updates immediately whenever layout, material,
/// corner radius, pane margin, appearance, or color scheme changes.
pub fn active_design_schema_id(settings: &AppSettings) -> Option<&'static str> {
    if settings.follow_omp_theme {
        return None;
    }
    let fallback_dark = !matches!(settings.appearance_mode, AppearanceMode::Light);
    let active_theme = settings.active_theme_id(fallback_dark);
    DESIGN_SCHEMAS
        .iter()
        .find(|s| {
            let rail_ok = s.layout != LayoutMode::Rail || settings.rail_side == s.rail_side;
            settings.layout == s.layout
                && rail_ok
                && settings.window_material == s.material
                && settings.appearance_mode == s.appearance
                && (settings.pane_radius - s.pane_radius).abs() < 0.5
                && (settings.pane_margin - s.pane_margin).abs() < 0.5
                && active_theme.eq_ignore_ascii_case(s.theme_id)
        })
        .map(|s| s.id)
}

// ── Disk Themes, OMP Theme Sync & Local Ghostty / Alacritty Importer ─────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSource {
    BuiltIn,
    CustomJson,
    Omp,
    Imported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicThemePack {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub source: ThemeSource,
    pub appearance: AppearanceMode,
    pub accent_rgb: u32,
    pub term_bg: u32,
    pub term_fg: u32,
    pub cursor_rgb: u32,
    pub selection_rgb: u32,
    pub ansi: [u32; 16],
}

impl DynamicThemePack {
    pub fn from_builtin(pack: &ThemePack) -> Self {
        Self {
            id: pack.id.to_string(),
            name: pack.name.to_string(),
            subtitle: pack.subtitle.to_string(),
            source: ThemeSource::BuiltIn,
            appearance: pack.appearance,
            accent_rgb: pack.accent_rgb(),
            term_bg: pack.term_bg,
            term_fg: pack.term_fg,
            cursor_rgb: pack.cursor_rgb,
            selection_rgb: pack.selection_rgb,
            ansi: pack.ansi,
        }
    }
}

static DISK_THEMES_CACHE: LazyLock<RwLock<Option<Vec<DynamicThemePack>>>> =
    LazyLock::new(|| RwLock::new(None));

/// Canonical user custom themes directory (`~/Library/Application Support/term-emu/themes`
/// on macOS, or `~/.config/term-emu/themes` fallback).
pub fn custom_themes_dir() -> PathBuf {
    dirs::data_dir()
        .map(|base| base.join("term-emu").join("themes"))
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
                .join("term-emu")
                .join("themes")
        })
}

fn secondary_config_themes_dir() -> Option<PathBuf> {
    let primary = custom_themes_dir();
    let cfg = dirs::home_dir()?.join(".config").join("term-emu").join("themes");
    (cfg != primary).then_some(cfg)
}

fn theme_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "custom-theme".to_string()
    } else {
        trimmed
    }
}

fn prettify_theme_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Custom Theme".to_string();
    }
    if trimmed.chars().any(|c| c.is_ascii_uppercase() || c == ' ') {
        return trimmed.to_string();
    }
    trimmed
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_ascii_uppercase().to_string();
                    s.push_str(chars.as_str());
                    s
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let s = raw
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim();
    let hex = s
        .strip_prefix('#')
        .or_else(|| s.strip_prefix("0x"))
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    match hex.len() {
        3 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let bytes = hex.as_bytes();
            let nibble = |b: u8| -> u32 {
                let v = match b {
                    b'0'..=b'9' => (b - b'0') as u32,
                    b'a'..=b'f' => (b - b'a' + 10) as u32,
                    b'A'..=b'F' => (b - b'A' + 10) as u32,
                    _ => 0,
                };
                (v << 4) | v
            };
            Some((nibble(bytes[0]) << 16) | (nibble(bytes[1]) << 8) | nibble(bytes[2]))
        }
        6 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => u32::from_str_radix(hex, 16).ok(),
        8 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u32::from_str_radix(&hex[..6], 16).ok()
        }
        _ => None,
    }
}

fn format_hex_rgb(rgb: u32) -> String {
    format!("#{:06x}", rgb & 0x00FF_FFFF)
}

fn xterm_256_to_rgb(idx: u8) -> u32 {
    const ANSI16: [u32; 16] = [
        0x1C2027, 0xE87E86, 0x76CE9B, 0xE2BF7D, 0x7AA6E8, 0xB89AE6, 0x73C7D9, 0xCFD6E0,
        0x565F6E, 0xF29BA1, 0x93DDB1, 0xEBD09B, 0x96BAF0, 0xCBB2F0, 0x92D7E5, 0xF3F6FA,
    ];
    if (idx as usize) < 16 {
        return ANSI16[idx as usize];
    }
    if idx >= 232 {
        let v = 8u32 + (idx - 232) as u32 * 10;
        return (v << 16) | (v << 8) | v;
    }
    let n = idx - 16;
    let ch = |v: u8| -> u32 { if v == 0 { 0 } else { 55 + v as u32 * 40 } };
    (ch(n / 36) << 16) | (ch((n % 36) / 6) << 8) | ch(n % 6)
}

fn detect_appearance_from_bg(bg_rgb: u32) -> AppearanceMode {
    if relative_luminance(rgb_hex(bg_rgb)) > 0.32 {
        AppearanceMode::Light
    } else {
        AppearanceMode::Dark
    }
}

fn fill_missing_ansi_slots(
    slots: [Option<u32>; 16],
    term_bg: u32,
    term_fg: u32,
    accent: u32,
    is_dark: bool,
) -> [u32; 16] {
    let template = theme_pack_by_id(if is_dark {
        "obsidian-liquid"
    } else {
        "alabaster-paper"
    });
    let mut ansi = [0u32; 16];
    for i in 0..8 {
        ansi[i] = slots[i].unwrap_or_else(|| match i {
            0 => hsla_to_hex_u32(mix_hsla(
                rgb_hex(term_bg),
                if is_dark { Hsla::white() } else { Hsla::black() },
                0.08,
            )),
            4 => accent,
            7 => term_fg,
            _ => template.ansi[i],
        });
    }
    for i in 8..16 {
        ansi[i] = slots[i].unwrap_or_else(|| match i {
            8 => hsla_to_hex_u32(mix_hsla(rgb_hex(term_bg), rgb_hex(term_fg), 0.38)),
            15 => hsla_to_hex_u32(mix_hsla(
                rgb_hex(term_fg),
                if is_dark { Hsla::white() } else { Hsla::black() },
                0.22,
            )),
            _ => hsla_to_hex_u32(mix_hsla(
                rgb_hex(ansi[i - 8]),
                if is_dark { Hsla::white() } else { Hsla::black() },
                if is_dark { 0.18 } else { 0.10 },
            )),
        });
    }
    ansi
}

fn parse_json_color_value(val: &Value) -> Option<u32> {
    match val {
        Value::String(s) => parse_hex_rgb(s).or_else(|| s.trim().parse::<u8>().ok().map(xterm_256_to_rgb)),
        Value::Number(n) => n.as_u64().and_then(|u| {
            if u <= 255 {
                Some(xterm_256_to_rgb(u as u8))
            } else if u <= 0x00FF_FFFF {
                Some(u as u32)
            } else {
                None
            }
        }),
        _ => None,
    }
}

fn parse_custom_json_theme(
    id_hint: &str,
    raw_json: &str,
    default_source: ThemeSource,
) -> Option<DynamicThemePack> {
    let Value::Object(obj) = serde_json::from_str::<Value>(raw_json).ok()? else {
        return None;
    };
    let lookup = |keys: &[&str]| -> Option<u32> {
        for &k in keys {
            if let Some(rgb) = obj.get(k).and_then(parse_json_color_value) {
                return Some(rgb);
            }
        }
        None
    };

    let term_bg = lookup(&["term_bg", "background", "bg"])?;
    let term_fg = lookup(&["term_fg", "foreground", "fg"])?;

    let mut ansi_slots = [None; 16];
    if let Some(arr) = obj
        .get("ansi")
        .or_else(|| obj.get("palette"))
        .and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().take(16).enumerate() {
            ansi_slots[idx] = parse_json_color_value(item);
        }
    }

    let appearance = obj
        .get("appearance")
        .or_else(|| obj.get("mode"))
        .and_then(Value::as_str)
        .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
            "light" => Some(AppearanceMode::Light),
            "dark" => Some(AppearanceMode::Dark),
            _ => None,
        })
        .unwrap_or_else(|| detect_appearance_from_bg(term_bg));
    let is_dark = !matches!(appearance, AppearanceMode::Light);

    let accent_rgb = lookup(&["accent", "accent_rgb", "primary"])
        .or(ansi_slots[4])
        .or(ansi_slots[6])
        .unwrap_or(if is_dark { 0x6B93D6 } else { 0x2563EB });
    let cursor_rgb = lookup(&["cursor", "cursor_rgb", "cursor_color"]).unwrap_or(term_fg);
    let selection_rgb = lookup(&["selection", "selection_rgb", "selection_background"])
        .unwrap_or(accent_rgb);
    let ansi = fill_missing_ansi_slots(ansi_slots, term_bg, term_fg, accent_rgb, is_dark);

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(theme_slug)
        .unwrap_or_else(|| theme_slug(id_hint));
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prettify_theme_name(id_hint));
    let subtitle = obj
        .get("subtitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match default_source {
            ThemeSource::Imported => "Imported theme".to_string(),
            ThemeSource::Omp => "Synced from OMP theme".to_string(),
            _ => "Custom JSON theme".to_string(),
        });
    let source = match obj
        .get("source")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("imported") => ThemeSource::Imported,
        Some("omp") => ThemeSource::Omp,
        Some("custom" | "custom_json") => ThemeSource::CustomJson,
        _ => default_source,
    };

    Some(DynamicThemePack {
        id,
        name,
        subtitle,
        source,
        appearance,
        accent_rgb,
        term_bg,
        term_fg,
        cursor_rgb,
        selection_rgb,
        ansi,
    })
}

fn resolve_omp_color(val: &Value, vars: &Map<String, Value>, depth: usize) -> Option<u32> {
    if depth > 8 {
        return None;
    }
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Some(rgb) = parse_hex_rgb(trimmed) {
                return Some(rgb);
            }
            if let Ok(idx) = trimmed.parse::<u8>() {
                return Some(xterm_256_to_rgb(idx));
            }
            let key = trimmed.strip_prefix('$').unwrap_or(trimmed);
            vars.get(key)
                .and_then(|next| resolve_omp_color(next, vars, depth + 1))
        }
        Value::Number(n) => n
            .as_u64()
            .and_then(|u| u8::try_from(u).ok())
            .map(xterm_256_to_rgb),
        _ => None,
    }
}

/// Parses an OMP theme JSON document (`vars` references + `colors` / `export` / `terminal`
/// sections), resolving variable chains and deriving any missing ANSI slots cleanly.
pub fn parse_omp_theme_json(id_hint: &str, raw_json: &str) -> Option<DynamicThemePack> {
    let Value::Object(obj) = serde_json::from_str::<Value>(raw_json).ok()? else {
        return None;
    };
    let empty_map = Map::new();
    let vars = obj
        .get("vars")
        .and_then(Value::as_object)
        .unwrap_or(&empty_map);
    let colors = obj.get("colors").and_then(Value::as_object);
    let export = obj.get("export").and_then(Value::as_object);
    let terminal = obj.get("terminal").and_then(Value::as_object);

    if colors.is_none() && export.is_none() && terminal.is_none() && vars.is_empty() {
        return None;
    }

    let lookup_in = |map: Option<&Map<String, Value>>, keys: &[&str]| -> Option<u32> {
        let m = map?;
        for &k in keys {
            if let Some(v) = m.get(k)
                && let Some(rgb) = resolve_omp_color(v, vars, 0)
            {
                return Some(rgb);
            }
        }
        None
    };

    let bg_found = lookup_in(terminal, &["background", "bg"])
        .or_else(|| lookup_in(export, &["pageBg", "background", "bg"]))
        .or_else(|| {
            lookup_in(
                colors,
                &[
                    "bg",
                    "background",
                    "pageBg",
                    "toolPendingBg",
                    "userMessageBg",
                ],
            )
        })
        .or_else(|| lookup_in(Some(vars), &["bg", "background", "base", "canvas"]));

    let fg_found = lookup_in(terminal, &["foreground", "fg"])
        .or_else(|| lookup_in(colors, &["fg", "foreground", "text", "mdText"]))
        .or_else(|| lookup_in(Some(vars), &["fg", "foreground", "text"]));

    let accent_found = lookup_in(
        colors,
        &["accent", "borderAccent", "border", "mdLink", "syntaxFunction"],
    )
    .or_else(|| lookup_in(Some(vars), &["accent", "blue", "primary"]));

    let err_found = lookup_in(colors, &["error", "diffRemoved", "toolDiffRemoved"])
        .or_else(|| lookup_in(Some(vars), &["red", "error"]));
    let ok_found = lookup_in(
        colors,
        &["success", "bashMode", "diffAdded", "toolDiffAdded", "syntaxString"],
    )
    .or_else(|| lookup_in(Some(vars), &["green", "success"]));
    let warn_found = lookup_in(colors, &["warning", "syntaxNumber"])
        .or_else(|| lookup_in(Some(vars), &["yellow", "amber", "orange", "warning"]));
    let purple_found = lookup_in(colors, &["syntaxKeyword", "thinkingHigh", "thinkingMedium"])
        .or_else(|| lookup_in(Some(vars), &["purple", "magenta", "mauve", "violet"]));
    let cyan_found = lookup_in(colors, &["syntaxType", "mdCode", "syntaxOperator"])
        .or_else(|| lookup_in(Some(vars), &["cyan", "teal", "aqua"]));
    let muted_found = lookup_in(colors, &["muted", "dim", "syntaxComment", "borderMuted"])
        .or_else(|| lookup_in(Some(vars), &["muted", "comment", "dim"]));

    let mut ansi_slots = [None; 16];
    let mut has_terminal_ansi = false;
    if let Some(arr) = terminal
        .and_then(|t| t.get("ansi").or_else(|| t.get("palette")))
        .and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().take(16).enumerate() {
            if let Some(rgb) = resolve_omp_color(item, vars, 0) {
                ansi_slots[idx] = Some(rgb);
                has_terminal_ansi = true;
            }
        }
    }

    if bg_found.is_none()
        && fg_found.is_none()
        && accent_found.is_none()
        && err_found.is_none()
        && ok_found.is_none()
        && !has_terminal_ansi
    {
        return None;
    }

    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prettify_theme_name(id_hint));
    let id = theme_slug(id_hint);

    let appearance = obj
        .get("appearance")
        .or_else(|| obj.get("mode"))
        .or_else(|| obj.get("variant"))
        .and_then(Value::as_str)
        .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
            "light" => Some(AppearanceMode::Light),
            "dark" => Some(AppearanceMode::Dark),
            _ => None,
        })
        .unwrap_or_else(|| {
            if let Some(bg) = bg_found {
                detect_appearance_from_bg(bg)
            } else {
                let lower = format!("{} {}", id, name).to_ascii_lowercase();
                if lower.contains("light") || lower.contains("latte") || lower.contains("dawn") {
                    AppearanceMode::Light
                } else {
                    AppearanceMode::Dark
                }
            }
        });
    let is_dark = !matches!(appearance, AppearanceMode::Light);

    let term_bg = bg_found.unwrap_or(if is_dark { 0x11131A } else { 0xF7F8FA });
    let term_fg = fg_found.unwrap_or(if is_dark { 0xE6EAF0 } else { 0x1C2026 });
    let accent_rgb = accent_found
        .or(ansi_slots[4])
        .or(cyan_found)
        .unwrap_or(if is_dark { 0x6B93D6 } else { 0x2563EB });
    let cursor_rgb = lookup_in(terminal, &["cursor", "cursor_color"])
        .or_else(|| lookup_in(colors, &["cursor"]))
        .unwrap_or(accent_rgb);
    let selection_rgb = lookup_in(terminal, &["selection", "selection_background"])
        .or_else(|| lookup_in(colors, &["selectedBg", "selection"]))
        .or_else(|| lookup_in(export, &["infoBg"]))
        .unwrap_or(accent_rgb);

    if ansi_slots[1].is_none() {
        ansi_slots[1] = err_found;
    }
    if ansi_slots[2].is_none() {
        ansi_slots[2] = ok_found;
    }
    if ansi_slots[3].is_none() {
        ansi_slots[3] = warn_found;
    }
    if ansi_slots[4].is_none() {
        ansi_slots[4] = accent_found;
    }
    if ansi_slots[5].is_none() {
        ansi_slots[5] = purple_found;
    }
    if ansi_slots[6].is_none() {
        ansi_slots[6] = cyan_found;
    }
    if ansi_slots[8].is_none() {
        ansi_slots[8] = muted_found;
    }
    let ansi = fill_missing_ansi_slots(ansi_slots, term_bg, term_fg, accent_rgb, is_dark);

    Some(DynamicThemePack {
        id,
        name,
        subtitle: "Synced from OMP theme".to_string(),
        source: ThemeSource::Omp,
        appearance,
        accent_rgb,
        term_bg,
        term_fg,
        cursor_rgb,
        selection_rgb,
        ansi,
    })
}

/// Parses a local Ghostty theme file (`background = #...`, `foreground = #...`,
/// `cursor-color = #...`, `selection-background = #...`, `palette = 0=#...`).
pub fn parse_ghostty_theme(name: &str, content: &str) -> Option<DynamicThemePack> {
    let mut term_bg: Option<u32> = None;
    let mut term_fg: Option<u32> = None;
    let mut cursor_rgb: Option<u32> = None;
    let mut selection_rgb: Option<u32> = None;
    let mut ansi_slots = [None; 16];
    let mut palette_count = 0usize;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match key.as_str() {
            "background" => term_bg = parse_hex_rgb(val),
            "foreground" => term_fg = parse_hex_rgb(val),
            "cursor-color" => cursor_rgb = parse_hex_rgb(val),
            "selection-background" => selection_rgb = parse_hex_rgb(val),
            "palette" => {
                if let Some((idx_s, color_s)) = val.split_once('=')
                    && let Ok(idx) = idx_s.trim().parse::<usize>()
                    && idx < 16
                    && let Some(rgb) = parse_hex_rgb(color_s)
                {
                    ansi_slots[idx] = Some(rgb);
                    palette_count += 1;
                }
            }
            _ => {}
        }
    }

    let bg = term_bg?;
    let fg = term_fg.or(ansi_slots[7]).or_else(|| {
        (palette_count >= 2).then(|| {
            if matches!(detect_appearance_from_bg(bg), AppearanceMode::Light) {
                0x1C2026
            } else {
                0xE6EAF0
            }
        })
    })?;

    let appearance = detect_appearance_from_bg(bg);
    let is_dark = !matches!(appearance, AppearanceMode::Light);
    let accent_rgb = ansi_slots[4]
        .or(ansi_slots[6])
        .or(cursor_rgb)
        .or(selection_rgb)
        .unwrap_or(if is_dark { 0x6B93D6 } else { 0x2563EB });
    let cursor = cursor_rgb.unwrap_or(fg);
    let selection = selection_rgb.unwrap_or(accent_rgb);
    let ansi = fill_missing_ansi_slots(ansi_slots, bg, fg, accent_rgb, is_dark);

    Some(DynamicThemePack {
        id: theme_slug(name),
        name: prettify_theme_name(name),
        subtitle: "Imported Ghostty theme".to_string(),
        source: ThemeSource::Imported,
        appearance,
        accent_rgb,
        term_bg: bg,
        term_fg: fg,
        cursor_rgb: cursor,
        selection_rgb: selection,
        ansi,
    })
}

fn strip_toml_inline_comment(raw: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return raw[..idx].trim(),
            _ => {}
        }
    }
    raw.trim()
}

/// Parses a local Alacritty `.toml` theme file (`[colors.primary]`, `[colors.cursor]`,
/// `[colors.selection]`, `[colors.normal]`, `[colors.bright]`).
pub fn parse_alacritty_toml_theme(name: &str, content: &str) -> Option<DynamicThemePack> {
    let mut section = String::new();
    let mut term_bg: Option<u32> = None;
    let mut term_fg: Option<u32> = None;
    let mut cursor_rgb: Option<u32> = None;
    let mut selection_rgb: Option<u32> = None;
    let mut ansi_slots = [None; 16];
    let mut palette_count = 0usize;

    for raw_line in content.lines() {
        let line = strip_toml_inline_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line.starts_with("[[") {
                section = "array".to_string();
            } else {
                section = line
                    .trim_matches(|c| c == '[' || c == ']')
                    .trim()
                    .to_ascii_lowercase();
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let raw_key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        let (eff_section, eff_key) = if let Some((sec_part, key_part)) = raw_key.rsplit_once('.') {
            (sec_part.trim(), key_part.trim())
        } else {
            (section.as_str(), raw_key.as_str())
        };

        let Some(rgb) = parse_hex_rgb(val) else {
            continue;
        };

        match (eff_section, eff_key) {
            ("colors.primary" | "primary", "background") => term_bg = Some(rgb),
            ("colors.primary" | "primary", "foreground") => term_fg = Some(rgb),
            ("colors.cursor" | "cursor", "cursor" | "cursor_color") => cursor_rgb = Some(rgb),
            ("colors.selection" | "selection", "background") => selection_rgb = Some(rgb),
            ("colors.normal" | "normal", color_name) => {
                if let Some(idx) = ansi_color_name_index(color_name) {
                    ansi_slots[idx] = Some(rgb);
                    palette_count += 1;
                }
            }
            ("colors.bright" | "bright", color_name) => {
                if let Some(idx) = ansi_color_name_index(color_name) {
                    ansi_slots[idx + 8] = Some(rgb);
                    palette_count += 1;
                }
            }
            _ => {}
        }
    }

    let bg = term_bg?;
    let fg = term_fg.or(ansi_slots[7]).or_else(|| {
        (palette_count >= 2).then(|| {
            if matches!(detect_appearance_from_bg(bg), AppearanceMode::Light) {
                0x1C2026
            } else {
                0xE6EAF0
            }
        })
    })?;

    let appearance = detect_appearance_from_bg(bg);
    let is_dark = !matches!(appearance, AppearanceMode::Light);
    let accent_rgb = ansi_slots[4]
        .or(ansi_slots[6])
        .or(cursor_rgb)
        .or(selection_rgb)
        .unwrap_or(if is_dark { 0x6B93D6 } else { 0x2563EB });
    let cursor = cursor_rgb.unwrap_or(fg);
    let selection = selection_rgb.unwrap_or(accent_rgb);
    let ansi = fill_missing_ansi_slots(ansi_slots, bg, fg, accent_rgb, is_dark);

    Some(DynamicThemePack {
        id: theme_slug(name),
        name: prettify_theme_name(name),
        subtitle: "Imported Alacritty theme".to_string(),
        source: ThemeSource::Imported,
        appearance,
        accent_rgb,
        term_bg: bg,
        term_fg: fg,
        cursor_rgb: cursor,
        selection_rgb: selection,
        ansi,
    })
}

fn ansi_color_name_index(name: &str) -> Option<usize> {
    match name {
        "black" => Some(0),
        "red" => Some(1),
        "green" => Some(2),
        "yellow" => Some(3),
        "blue" => Some(4),
        "magenta" => Some(5),
        "cyan" => Some(6),
        "white" => Some(7),
        _ => None,
    }
}

fn scan_custom_themes_dir(dir: &Path, out: &mut Vec<DynamicThemePack>) {
    const MAX_BYTES: u64 = 1024 * 1024;
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();

    for path in paths {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_BYTES {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "json" | "toml") {
            continue;
        }
        let Some(stem) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let parsed = if ext == "toml" {
            parse_alacritty_toml_theme(stem, &raw)
        } else {
            parse_custom_json_theme(stem, &raw, ThemeSource::CustomJson)
                .or_else(|| parse_omp_theme_json(stem, &raw))
        };
        if let Some(pack) = parsed {
            out.push(pack);
        }
    }
}

fn load_disk_themes_uncached() -> Vec<DynamicThemePack> {
    let mut loaded: Vec<DynamicThemePack> = Vec::new();
    let mut seen_ids: std::collections::HashSet<String> = THEME_PACKS
        .iter()
        .map(|p| p.id.to_ascii_lowercase())
        .collect();

    // 1. User custom & imported themes in primary & secondary directories.
    let mut custom_raw = Vec::new();
    scan_custom_themes_dir(&custom_themes_dir(), &mut custom_raw);
    if let Some(cfg_dir) = secondary_config_themes_dir() {
        scan_custom_themes_dir(&cfg_dir, &mut custom_raw);
    }
    for mut pack in custom_raw {
        let key = pack.id.to_ascii_lowercase();
        if seen_ids.contains(&key) {
            pack.id = format!("{}-custom", pack.id);
        }
        if seen_ids.insert(pack.id.to_ascii_lowercase()) {
            loaded.push(pack);
        }
    }

    // 2. Live OMP themes from `<omp_agent_dir>/themes/*.json`.
    for omp_file in term_core::discover_omp_theme_files() {
        if let Some(mut pack) = parse_omp_theme_json(&omp_file.id, &omp_file.raw_json) {
            let key = pack.id.to_ascii_lowercase();
            if seen_ids.contains(&key) {
                pack.id = format!("omp-{}", pack.id);
            }
            if seen_ids.insert(pack.id.to_ascii_lowercase()) {
                loaded.push(pack);
            }
        }
    }

    loaded
}

/// Rescans disk theme directories (`custom_themes_dir()`, `~/.config/term-emu/themes/`,
/// and OMP's `themes/*.json`) and refreshes the in-memory theme catalog.
pub fn reload_disk_themes() {
    let fresh = load_disk_themes_uncached();
    *DISK_THEMES_CACHE.write() = Some(fresh);
}

/// Returns all built-in + custom JSON + imported + OMP themes available in TermEmu.
pub fn all_available_themes() -> Vec<DynamicThemePack> {
    let disk: Vec<DynamicThemePack> = {
        let read = DISK_THEMES_CACHE.read();
        if let Some(cached) = read.as_ref() {
            cached.clone()
        } else {
            drop(read);
            let fresh = load_disk_themes_uncached();
            let mut write = DISK_THEMES_CACHE.write();
            write.get_or_insert(fresh).clone()
        }
    };

    let mut all = Vec::with_capacity(THEME_PACKS.len() + disk.len());
    for pack in THEME_PACKS {
        all.push(DynamicThemePack::from_builtin(pack));
    }
    all.extend(disk);
    all
}

fn canonical_theme_alias(id: &str) -> &str {
    match id {
        "catppuccin-mocha" => "catppuccin",
        "dracula" => "dracula-glass",
        "nord-frost" => "nord",
        "gruvbox" => "gruvbox-dark",
        "solarized" => "solarized-dark",
        "everforest" => "everforest-dark",
        "kanagawa" => "kanagawa-wave",
        "alabaster" => "alabaster-paper",
        "synthwave" => "synthwave-midnight",
        _ => id,
    }
}

fn find_theme_in(themes: &[DynamicThemePack], query: &str, prefer_omp: bool) -> Option<DynamicThemePack> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slug = theme_slug(trimmed);
    let aliased = canonical_theme_alias(&slug);

    if prefer_omp {
        if let Some(hit) = themes.iter().find(|t| {
            t.source == ThemeSource::Omp
                && (t.id.eq_ignore_ascii_case(trimmed)
                    || t.id.eq_ignore_ascii_case(&slug)
                    || t.id
                        .strip_prefix("omp-")
                        .is_some_and(|rest| rest.eq_ignore_ascii_case(&slug))
                    || theme_slug(&t.name) == slug)
        }) {
            return Some(hit.clone());
        }
    }

    themes
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(trimmed))
        .or_else(|| themes.iter().find(|t| t.id.eq_ignore_ascii_case(&slug)))
        .or_else(|| themes.iter().find(|t| t.id.eq_ignore_ascii_case(aliased)))
        .or_else(|| themes.iter().find(|t| theme_slug(&t.name) == slug))
        .cloned()
}

/// Resolves the effective `DynamicThemePack` for the active settings, optional hover
/// preview override, OMP theme sync setting, and resolved dark/light appearance.
pub fn resolve_effective_theme_pack(
    settings: &AppSettings,
    preview_theme_id: Option<&str>,
    is_dark: bool,
) -> DynamicThemePack {
    let themes = all_available_themes();

    if let Some(pid) = preview_theme_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(pack) = find_theme_in(&themes, pid, false)
    {
        return pack;
    }

    if settings.follow_omp_theme {
        let sel = term_core::read_omp_theme_selection();
        let omp_target = if is_dark {
            sel.dark.or(sel.light)
        } else {
            sel.light.or(sel.dark)
        };
        if let Some(omp_name) = omp_target
            && let Some(pack) = find_theme_in(&themes, &omp_name, true)
        {
            return pack;
        }
    }

    let paired_id = settings.active_theme_id(is_dark);
    if let Some(pack) = find_theme_in(&themes, paired_id, false) {
        return pack;
    }

    if !settings.theme_id.trim().is_empty()
        && settings.theme_id != paired_id
        && let Some(pack) = find_theme_in(&themes, &settings.theme_id, false)
    {
        return pack;
    }

    DynamicThemePack::from_builtin(theme_pack_by_id(if is_dark {
        "obsidian-liquid"
    } else {
        "alabaster-paper"
    }))
}

/// Imports a local TermEmu JSON, OMP JSON, Ghostty theme, or Alacritty `.toml` theme file,
/// normalizes it into `custom_themes_dir()/<slug>.json`, refreshes the disk cache, and
/// returns the imported `DynamicThemePack`.
pub fn import_theme_file_to_disk(path: &Path) -> anyhow::Result<DynamicThemePack> {
    const MAX_THEME_BYTES: u64 = 2 * 1024 * 1024;
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat theme file {}", path.display()))?;
    if !meta.is_file() {
        anyhow::bail!("theme path is not a regular file: {}", path.display());
    }
    if meta.len() > MAX_THEME_BYTES {
        anyhow::bail!("theme file exceeds 2 MB limit: {}", path.display());
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("failed to read theme file {}", path.display()))?;
    let name_hint = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("imported-theme");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let mut pack = if ext == "json" || content.trim_start().starts_with('{') {
        parse_custom_json_theme(name_hint, &content, ThemeSource::Imported)
            .or_else(|| parse_omp_theme_json(name_hint, &content))
    } else if ext == "toml"
        || content.contains("[colors.")
        || content.contains("[primary]")
    {
        parse_alacritty_toml_theme(name_hint, &content)
            .or_else(|| parse_ghostty_theme(name_hint, &content))
    } else {
        parse_ghostty_theme(name_hint, &content)
            .or_else(|| parse_alacritty_toml_theme(name_hint, &content))
            .or_else(|| parse_custom_json_theme(name_hint, &content, ThemeSource::Imported))
            .or_else(|| parse_omp_theme_json(name_hint, &content))
    }
    .ok_or_else(|| {
        anyhow::anyhow!(
            "Unrecognized theme format in {} (expected TermEmu JSON, OMP JSON, Ghostty, or Alacritty .toml)",
            path.display()
        )
    })?;

    pack.source = ThemeSource::Imported;
    if THEME_PACKS
        .iter()
        .any(|b| b.id.eq_ignore_ascii_case(&pack.id))
    {
        pack.id = format!("{}-custom", pack.id);
    }

    let dir = custom_themes_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create themes directory {}", dir.display()))?;
    let dest = dir.join(format!("{}.json", pack.id));
    let ansi_hex: Vec<String> = pack.ansi.iter().map(|&c| format_hex_rgb(c)).collect();
    let normalized = serde_json::json!({
        "id": pack.id,
        "name": pack.name,
        "subtitle": pack.subtitle,
        "source": "imported",
        "appearance": if matches!(pack.appearance, AppearanceMode::Light) { "light" } else { "dark" },
        "accent": format_hex_rgb(pack.accent_rgb),
        "term_bg": format_hex_rgb(pack.term_bg),
        "term_fg": format_hex_rgb(pack.term_fg),
        "cursor": format_hex_rgb(pack.cursor_rgb),
        "selection": format_hex_rgb(pack.selection_rgb),
        "ansi": ansi_hex,
    });
    let json = serde_json::to_string_pretty(&normalized)
        .context("failed to serialize normalized theme JSON")?;
    let tmp = dest.with_extension("json.tmp");
    fs::write(&tmp, json).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, &dest)
        .with_context(|| format!("failed to save imported theme {}", dest.display()))?;
    reload_disk_themes();
    Ok(pack)
}

// ── Wallpaper Decoder (max 2560×1600, BGRA single-frame RenderImage) ─────────

fn detect_image_format(path: &Path, bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormat::Bmp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(ImageFormat::Tiff);
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Some(ImageFormat::Ico);
    }

    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        "ico" => Some(ImageFormat::Ico),
        "svg" => Some(ImageFormat::Svg),
        _ => None,
    }
}

fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn png_adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    out.extend_from_slice(&png_crc32(chunk_type, data).to_be_bytes());
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = (width as usize) * 4;
    let mut raw = Vec::with_capacity((height as usize) * (1 + stride));
    for y in 0..height as usize {
        raw.push(0); // PNG filter type 0 (None)
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    let num_blocks = raw.len().div_ceil(65535).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + num_blocks * 5 + 4);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no preset dict, check bits valid
    let mut offset = 0;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(65535);
        let is_last = offset + len == raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len16 = len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&png_adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit channel depth
    ihdr[9] = 6; // RGBA
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn downsample_bgra_to_rgba(
    src_bgra: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;
    let max_x = (src_w.saturating_sub(1)) as f32;
    let max_y = (src_h.saturating_sub(1)) as f32;

    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, max_y);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh.saturating_sub(1));
        let wy = fy - y0 as f32;
        let wy0 = 1.0 - wy;
        let row0 = y0 * sw * 4;
        let row1 = y1 * sw * 4;
        let dst_row = y * dw * 4;

        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw.saturating_sub(1));
            let wx = fx - x0 as f32;
            let wx0 = 1.0 - wx;

            let w00 = wx0 * wy0;
            let w10 = wx * wy0;
            let w01 = wx0 * wy;
            let w11 = wx * wy;

            let i00 = row0 + x0 * 4;
            let i10 = row0 + x1 * 4;
            let i01 = row1 + x0 * 4;
            let i11 = row1 + x1 * 4;

            let sample = |ch: usize| -> u8 {
                let v = src_bgra[i00 + ch] as f32 * w00
                    + src_bgra[i10 + ch] as f32 * w10
                    + src_bgra[i01 + ch] as f32 * w01
                    + src_bgra[i11 + ch] as f32 * w11;
                v.round().clamp(0.0, 255.0) as u8
            };

            // Source is BGRA; emit RGBA for PNG encoding (GPUI swizzles RGBA -> BGRA).
            let di = dst_row + x * 4;
            out[di] = sample(2);
            out[di + 1] = sample(1);
            out[di + 2] = sample(0);
            out[di + 3] = sample(3);
        }
    }
    out
}

/// Decodes a local wallpaper image into a GPU-ready single-frame BGRA `Arc<RenderImage>`,
/// automatically downscaling oversized images to fit within `2560×1600` while preserving
/// aspect ratio.
pub fn decode_wallpaper_render_image(path: &Path) -> anyhow::Result<Arc<RenderImage>> {
    const MAX_WALLPAPER_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_WALLPAPER_W: u32 = 2560;
    const MAX_WALLPAPER_H: u32 = 1600;

    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat wallpaper {}", path.display()))?;
    if !meta.is_file() {
        anyhow::bail!("wallpaper path is not a file: {}", path.display());
    }
    if meta.len() == 0 || meta.len() > MAX_WALLPAPER_BYTES {
        anyhow::bail!(
            "wallpaper file size must be between 1 byte and 64 MB: {}",
            path.display()
        );
    }

    let bytes = fs::read(path)
        .with_context(|| format!("failed to read wallpaper {}", path.display()))?;
    let format = detect_image_format(path, &bytes)
        .ok_or_else(|| anyhow::anyhow!("unsupported wallpaper image format: {}", path.display()))?;

    let svg_renderer = SvgRenderer::new(Arc::new(()));
    let decoded = Image::from_bytes(format, bytes)
        .to_image_data(svg_renderer.clone())
        .with_context(|| format!("failed to decode wallpaper {}", path.display()))?;

    let sz = decoded.size(0);
    let src_w = sz.width.0.max(0) as u32;
    let src_h = sz.height.0.max(0) as u32;
    if src_w == 0 || src_h == 0 {
        anyhow::bail!("wallpaper image has zero dimensions: {}", path.display());
    }

    if src_w <= MAX_WALLPAPER_W && src_h <= MAX_WALLPAPER_H && decoded.frame_count() == 1 {
        return Ok(decoded);
    }

    let scale = (MAX_WALLPAPER_W as f64 / src_w as f64)
        .min(MAX_WALLPAPER_H as f64 / src_h as f64)
        .min(1.0);
    let dst_w = ((src_w as f64 * scale).round() as u32).clamp(1, MAX_WALLPAPER_W);
    let dst_h = ((src_h as f64 * scale).round() as u32).clamp(1, MAX_WALLPAPER_H);

    let src_bgra = decoded
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("decoded wallpaper missing frame 0 pixel buffer"))?;
    let expected_len = (src_w as usize) * (src_h as usize) * 4;
    if src_bgra.len() < expected_len {
        anyhow::bail!("decoded wallpaper pixel buffer truncated");
    }

    let rgba = downsample_bgra_to_rgba(src_bgra, src_w, src_h, dst_w, dst_h);
    let png = encode_rgba_png(dst_w, dst_h, &rgba);
    Image::from_bytes(ImageFormat::Png, png)
        .to_image_data(svg_renderer)
        .context("failed to finalize downscaled wallpaper render image")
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

    // Midtone contrast curve around 0.5 + strong ±0.28 lightness shift across -0.35..=0.35.
    let contrast_mult = (1.0 + adj.contrast * 2.0).clamp(0.30, 1.90);
    let bright = adj.brightness * 0.80;
    r = ((r - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    g = ((g - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);
    b = ((b - 0.5) * contrast_mult + 0.5 + bright).clamp(0.0, 1.0);

    if adj.warmth.abs() > 0.001 {
        let w = adj.warmth * 0.40;
        r = (r + w).clamp(0.0, 1.0);
        g = (g + w * 0.22).clamp(0.0, 1.0);
        b = (b - w).clamp(0.0, 1.0);
    }

    if adj.saturation.abs() > 0.001 || adj.vibrance.abs() > 0.001 {
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let sat = if adj.saturation <= -0.999 {
            0.0
        } else {
            (1.0 + adj.saturation + adj.vibrance * (1.0 - chroma)).clamp(0.0, 2.2)
        };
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

/// Resolves whether the app should render in dark mode for `settings`, honoring
/// `AppearanceMode::System` via live macOS `cx.window_appearance()`.
pub fn effective_is_dark(settings: &AppSettings, cx: &App) -> bool {
    let os_is_dark = matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    settings.appearance_mode.is_dark(os_is_dark)
}

/// Syncs TermEmu's active settings, optional hover-preview theme override, material, and
/// color adjustments into `gpui_kit::component::Theme`.
///
/// Pass `allow_os_appearance_sync = false` during transient hover previews so the native
/// macOS window chrome never flickers.
pub fn sync_kit_theme_with_override(
    settings: &AppSettings,
    preview_theme_id: Option<&str>,
    allow_os_appearance_sync: bool,
    cx: &mut App,
) {
    set_app_zoom_atomic(settings.app_zoom);
    cx.set_reduce_motion(settings.reduce_motion);

    if allow_os_appearance_sync {
        match settings.appearance_mode {
            AppearanceMode::Dark => cx.set_window_appearance(Some(WindowAppearance::Dark)),
            AppearanceMode::Light => cx.set_window_appearance(Some(WindowAppearance::Light)),
            AppearanceMode::System => cx.set_window_appearance(None),
        }
    }

    let base_is_dark = effective_is_dark(settings, cx);
    let pack = resolve_effective_theme_pack(settings, preview_theme_id, base_is_dark);
    let is_dark = if preview_theme_id.is_some() {
        pack.appearance.is_dark(base_is_dark)
    } else {
        base_is_dark
    };

    let mode = if is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    if cx.theme().mode != mode {
        KitTheme::change(mode, None, cx);
    }

    let adj = &settings.color_adjustments;
    let zoom = settings.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM);
    let contrast = if settings.chrome_contrast.is_finite() {
        settings
            .chrome_contrast
            .clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST)
    } else {
        DEFAULT_CHROME_CONTRAST
    };

    let pack_matches_mode = preview_theme_id.is_some()
        || settings.follow_omp_theme
        || pack.source != ThemeSource::BuiltIn
        || pack.appearance.is_dark(is_dark) == is_dark;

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
                rgb_hex(pack.accent_rgb)
            } else if is_dark {
                rgb_hex(0x6B93D6)
            } else {
                rgb_hex(0x2563EB)
            }
        }
    };

    let bg = adjust_hsla(base_bg, adj);
    let fg = ensure_min_contrast(adjust_hsla(base_fg, adj), bg, 4.5);
    let primary = adjust_hsla(primary_raw, adj);
    let primary_fg = legible_on(primary, rgb_hex(0x0B0D10), rgb_hex(0xF8FAFC));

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
    let muted_fg = ensure_min_contrast(mix_hsla(fg, bg, 0.42), bg, 3.2);
    let ansi = |idx: usize| adjust_hsla(rgb_hex(pack.ansi[idx]), adj);
    let success = ensure_min_contrast(ansi(2), bg, 4.5);
    let warning = ensure_min_contrast(ansi(3), bg, 4.5);
    let danger = ensure_min_contrast(ansi(1), bg, 4.5);
    let info = ensure_min_contrast(ansi(4), bg, 4.5);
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

    let resolved_mono = resolve_mono_font_family(&settings.font_family);
    let root_bg = if crate::startup::prefers_opaque_backdrop(settings) {
        bg
    } else {
        gpui_kit::transparent_black()
    };

    KitTheme::update(cx, |theme| {
        theme.font_family = SharedString::from(UI_FONT_SANS);
        theme.mono_font_family = resolved_mono;
        theme.font_size = gpui_kit::px(13.0 * zoom);
        theme.mono_font_size = gpui_kit::px(settings.font_size * zoom);
        theme.radius = gpui_kit::px((settings.pane_radius * 0.78).clamp(2.0, 10.0) * zoom);
        theme.radius_lg = gpui_kit::px(settings.pane_radius.clamp(4.0, 16.0) * zoom);
        theme.focus_ring = false;
        theme.shadow = false;

        let c = &mut theme.colors;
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
        c.slider_thumb = if is_dark {
            rgb_hex(0xF1F4F8)
        } else {
            rgb_hex(0xFFFFFF)
        };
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

        let editor_fg = fg;
        let c_comment = mix_hsla(editor_fg, bg, 0.50);
        let c_line_num = mix_hsla(editor_fg, bg, 0.58);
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
                "info": hex(info),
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
                    "punctuation": { "color": hex(mix_hsla(editor_fg, bg, 0.25)) },
                    "punctuation.bracket": { "color": hex(mix_hsla(editor_fg, bg, 0.20)) },
                    "punctuation.delimiter": { "color": hex(mix_hsla(editor_fg, bg, 0.28)) },
                    "variable": { "color": hex(editor_fg) },
                    "variable.special": { "color": hex(ansi(1)) }
                }
            }
        });
        if let Ok(parsed) = serde_json::from_value::<HighlightTheme>(hl_json) {
            theme.highlight_theme = Arc::new(parsed);
        }
    });
}

/// Syncs TermEmu's active settings, color scheme, material, and 6-slider adjustments
/// into `gpui_kit::component::Theme` so every component reads coherent semantic tokens.
pub fn sync_kit_theme(settings: &AppSettings, cx: &mut App) {
    sync_kit_theme_with_override(settings, None, true, cx);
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
    pub surface_raised: Hsla,
    pub surface_sunken: Hsla,
    pub code_bg: Hsla,
    pub diff_add_bg: Hsla,
    pub diff_add_fg: Hsla,
    pub diff_del_bg: Hsla,
    pub diff_del_fg: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub info: Hsla,
    pub term_fg: Hsla,
    pub term_bg: Hsla,
    pub cursor_color: Hsla,
    pub selection_bg: Hsla,
    pub search_match_bg: Hsla,
    pub search_active_bg: Hsla,
    pub ansi_palette: [Hsla; 16],
    pub color_adjustments: ColorAdjustments,
    pub bold_is_bright: bool,
    pub unfocused_pane_opacity: f32,
    pub font_family: SharedString,
    pub nerd_font_fallbacks: Option<FontFallbacks>,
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

/// Maps user-facing Window/Pane opacity percentages (`0.20..=1.0` / `0.10..=1.0`) smoothly
/// and monotonically to `(window_bg_alpha, rail_alpha, pane_alpha, pill_alpha)` with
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
        // WindowBackgroundAppearance::Blurred / Transparent, while floating pills smoothly
        // scale down to 0.38 instead of saturating at 0.72-0.78.
        WindowMaterial::LiquidGlass | WindowMaterial::Clear => {
            let w = window_opacity.clamp(0.20, 1.0);
            let p = pane_opacity.clamp(0.10, 1.0);
            let t = (w - 0.20) / 0.80;
            let pill = (0.38 + 0.62 * t).clamp(0.38, 1.0);
            (0.0, w, p, pill)
        }
    }
}

impl ThemeTokens {
    pub fn from_settings(settings: &AppSettings, cx: &App) -> Self {
        Self::from_settings_with_override(settings, None, cx)
    }

    pub fn from_settings_with_override(
        settings: &AppSettings,
        preview_theme_id: Option<&str>,
        cx: &App,
    ) -> Self {
        let kt = cx.theme();
        let base_is_dark = effective_is_dark(settings, cx);
        let pack = resolve_effective_theme_pack(settings, preview_theme_id, base_is_dark);
        let is_dark = if preview_theme_id.is_some() {
            pack.appearance.is_dark(base_is_dark)
        } else {
            base_is_dark
        };
        let zoom = settings.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM);
        let has_wallpaper = !settings.background_image.path.trim().is_empty();

        let (win_alpha, mut rail_alpha, mut pane_alpha, mut pill_alpha) = compute_surface_alphas(
            settings.window_material,
            settings.window_opacity,
            settings.pane_opacity,
        );

        let mut taskbar_alpha = if settings.window_material == WindowMaterial::Solid {
            1.0
        } else {
            pill_alpha
        };

        // In Solid mode with an active wallpaper, let panes and rail honor pane_opacity
        // (using a sane translucent default when pane_opacity was left at 1.0) so the
        // wallpaper composites cleanly behind panes immediately.
        if has_wallpaper && settings.window_material == WindowMaterial::Solid {
            let wp_alpha = if settings.pane_opacity >= 0.995 {
                0.82
            } else {
                settings.pane_opacity.clamp(0.10, 0.995)
            };
            pane_alpha = wp_alpha;
            rail_alpha = wp_alpha;
            taskbar_alpha = (wp_alpha + 0.06).clamp(0.38, 0.96);
        } else if !is_dark && settings.window_material != WindowMaterial::Solid {
            // Light-mode glass lift keeps frosted daylight surfaces crisp without washing out text.
            let lift_light = |a: f32| -> f32 { (1.0 - (1.0 - a) * 0.65).clamp(0.0, 1.0) };
            rail_alpha = lift_light(rail_alpha);
            pane_alpha = lift_light(pane_alpha);
            pill_alpha = lift_light(pill_alpha);
            taskbar_alpha = lift_light(taskbar_alpha);
        }

        let pack_matches_mode = preview_theme_id.is_some()
            || settings.follow_omp_theme
            || pack.source != ThemeSource::BuiltIn
            || pack.appearance.is_dark(is_dark) == is_dark;

        let adj = settings.color_adjustments;
        let mut ansi_palette = [Hsla::transparent_black(); 16];
        for (i, &hex) in pack.ansi.iter().enumerate() {
            ansi_palette[i] = adjust_hsla(rgb_hex(hex), &adj);
        }

        let term_bg_base = if pack_matches_mode {
            adjust_hsla(rgb_hex(pack.term_bg), &adj)
        } else {
            adjust_hsla(
                rgb_hex(if is_dark { 0x0D0F13 } else { 0xF6F7F9 }),
                &adj,
            )
        };
        let term_fg_raw = if pack_matches_mode {
            adjust_hsla(rgb_hex(pack.term_fg), &adj)
        } else {
            kt.foreground
        };
        let term_fg = ensure_min_contrast(term_fg_raw, term_bg_base, 4.5);
        let cursor_color = adjust_hsla(rgb_hex(pack.cursor_rgb), &adj);
        let selection_bg = adjust_hsla(rgb_hex(pack.selection_rgb), &adj).opacity(0.30);

        let row_height = match settings.ui_density {
            UiDensity::Compact => gpui_kit::px(24.0 * zoom),
            UiDensity::Comfortable => gpui_kit::px(28.0 * zoom),
            UiDensity::Spacious => gpui_kit::px(32.0 * zoom),
        };

        let font_family = resolve_mono_font_family(&settings.font_family);
        let nerd_font_fallbacks = detected_nerd_font_fallbacks();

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

        let text = ensure_min_contrast(kt.foreground, term_bg_base, 4.5);
        let text_muted = ensure_min_contrast(mix_hsla(text, term_bg_base, 0.34), term_bg_base, 3.2);
        let text_faint = ensure_min_contrast(mix_hsla(text, term_bg_base, 0.45), term_bg_base, 2.5);

        let success = ensure_min_contrast(ansi_palette[2], term_bg_base, 4.5);
        let warning = ensure_min_contrast(ansi_palette[3], term_bg_base, 4.5);
        let danger = ensure_min_contrast(ansi_palette[1], term_bg_base, 4.5);
        let info_base = if ansi_palette[4].s < 0.12 && adj.saturation > -0.95 {
            mix_hsla(ansi_palette[4], kt.primary, 0.65)
        } else {
            ansi_palette[4]
        };
        let info = ensure_min_contrast(info_base, term_bg_base, 4.5);

        let surface_raised = if is_dark {
            mix_hsla(term_bg_base, Hsla::white(), (0.055 * contrast).clamp(0.03, 0.12))
        } else {
            mix_hsla(term_bg_base, Hsla::white(), 0.72)
        };
        let surface_sunken = if is_dark {
            mix_hsla(term_bg_base, Hsla::black(), (0.24 * contrast).clamp(0.14, 0.36))
        } else {
            mix_hsla(term_bg_base, Hsla::black(), (0.05 * contrast).clamp(0.03, 0.10))
        };
        let code_bg = if is_dark {
            mix_hsla(term_bg_base, Hsla::white(), 0.038)
        } else {
            mix_hsla(term_bg_base, Hsla::black(), 0.042)
        };

        let diff_tint_a = if is_dark { 0.16 } else { 0.14 };
        let diff_add_bg = success.opacity(diff_tint_a);
        let diff_add_fg = ensure_min_contrast(
            success,
            mix_hsla(term_bg_base, success, diff_tint_a),
            4.5,
        );
        let diff_del_bg = danger.opacity(diff_tint_a);
        let diff_del_fg = ensure_min_contrast(
            danger,
            mix_hsla(term_bg_base, danger, diff_tint_a),
            4.5,
        );

        Self {
            window_bg: if crate::startup::prefers_opaque_backdrop(settings) {
                term_bg_base
            } else if win_alpha <= 0.001 {
                gpui_kit::transparent_black()
            } else {
                kt.sidebar.opacity(win_alpha)
            },
            rail_bg: if settings.window_material == WindowMaterial::Solid {
                if has_wallpaper {
                    kt.sidebar.opacity(rail_alpha)
                } else {
                    kt.sidebar
                }
            } else if settings.window_material == WindowMaterial::LiquidGlass {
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
            taskbar_bg: {
                let base = if is_dark {
                    mix_hsla(term_bg_base, Hsla::black(), 0.28)
                } else {
                    mix_hsla(term_bg_base, Hsla::white(), 0.56)
                };
                base.opacity(taskbar_alpha)
            },
            taskbar_border: if is_dark {
                Hsla::white().opacity(0.11)
            } else {
                Hsla::black().opacity(0.12)
            },
            pane_bg: term_bg_base.opacity(pane_alpha),
            pane_header_bg: if settings.window_material == WindowMaterial::Solid {
                let base = mix_hsla(term_bg_base, kt.sidebar, 0.32);
                if has_wallpaper {
                    base.opacity(pane_alpha)
                } else {
                    base
                }
            } else if is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            },
            pane_border: border_subtle,
            surface_dialog: kt.popover.opacity(
                if settings.window_material == WindowMaterial::Solid {
                    1.0
                } else {
                    0.97
                },
            ),
            surface_raised,
            surface_sunken,
            code_bg,
            diff_add_bg,
            diff_add_fg,
            diff_del_bg,
            diff_del_fg,
            border_subtle,
            border_strong,
            hover_bg,
            active_bg,
            text,
            text_muted,
            text_faint,
            accent: kt.primary,
            success,
            warning,
            danger,
            info,
            term_fg,
            term_bg: term_bg_base,
            cursor_color,
            selection_bg,
            search_match_bg: warning.opacity(0.28),
            search_active_bg: warning.opacity(0.68),
            ansi_palette,
            color_adjustments: adj,
            bold_is_bright: settings.bold_is_bright,
            unfocused_pane_opacity: settings.unfocused_pane_opacity,
            font_family: font_family.clone(),
            nerd_font_fallbacks,
            font_size: gpui_kit::px(settings.font_size * zoom),
            line_height_multiplier: settings.line_height_multiplier,
            pane_padding: gpui_kit::px(settings.pane_padding * zoom),
            pane_padding_y: gpui_kit::px(settings.pane_padding_y * zoom),
            pane_margin: gpui_kit::px(settings.pane_margin * zoom),
            pane_radius: gpui_kit::px(settings.pane_radius * zoom),
            row_height,
            ui_sans: SharedString::from(UI_FONT_SANS),
            ui_mono: font_family,
            is_dark,
        }
    }

    /// Exports the active calibrated terminal RGB palette for answering OSC 4 / 10 / 11 / 12 queries.
    pub fn query_palette(&self) -> TerminalQueryPalette {
        let mut ansi = [(0u8, 0u8, 0u8); 16];
        for (i, &c) in self.ansi_palette.iter().enumerate() {
            ansi[i] = hsla_to_rgb_u8(c);
        }
        TerminalQueryPalette {
            fg: hsla_to_rgb_u8(self.term_fg),
            bg: hsla_to_rgb_u8(self.term_bg),
            cursor: hsla_to_rgb_u8(self.cursor_color),
            ansi,
        }
    }

    /// Exports active app theme accents for the built-in shell prompt renderer.
    pub fn prompt_theme_accents(&self) -> PromptThemeAccents {
        PromptThemeAccents {
            is_dark: self.is_dark,
            bg: hsla_to_rgb_u8(self.term_bg),
            fg: hsla_to_rgb_u8(self.term_fg),
            accent: hsla_to_rgb_u8(self.accent),
            success: hsla_to_rgb_u8(self.success),
            warning: hsla_to_rgb_u8(self.warning),
            danger: hsla_to_rgb_u8(self.danger),
            info: hsla_to_rgb_u8(self.info),
            muted: hsla_to_rgb_u8(self.text_muted),
        }
    }

    /// Returns a theme-calibrated syntax highlighting color for common token kinds.
    pub fn syntax_color_for_kind(&self, kind: &str) -> Hsla {
        match kind {
            "comment" | "comment.doc" | "hint" => mix_hsla(self.term_fg, self.term_bg, 0.50),
            "string" => self.ansi_palette[2],
            "string.escape" | "type" | "constructor" | "enum" | "property" | "label" => {
                self.ansi_palette[6]
            }
            "string.regex" | "attribute" | "preproc" | "macro" | "variable.special" => {
                self.ansi_palette[1]
            }
            "keyword" => self.ansi_palette[5],
            "function" | "title" => self.ansi_palette[4],
            "number" | "boolean" | "constant" => self.ansi_palette[3],
            "operator" => mix_hsla(self.term_fg, self.ansi_palette[5], 0.35),
            "punctuation" | "punctuation.bracket" | "punctuation.delimiter" => {
                mix_hsla(self.term_fg, self.term_bg, 0.25)
            }
            "diff.add" | "add" | "inserted" => self.diff_add_fg,
            "diff.del" | "del" | "deleted" => self.diff_del_fg,
            _ => self.term_fg,
        }
    }

    /// 6 harmonious, theme-derived series colors for inline charts and diagrams,
    /// adapting automatically across all TermEmu themes and light/dark modes.
    pub fn chart_palette(&self) -> [Hsla; 6] {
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
        let dim = |c: Hsla| mix_hsla(c, self.term_bg, 0.36);
        match color {
            Color::Named(named) => match named {
                NamedColor::Foreground | NamedColor::BrightForeground => {
                    if is_fg && flags.contains(Flags::DIM) {
                        Some(dim(self.term_fg))
                    } else {
                        Some(self.term_fg)
                    }
                }
                NamedColor::DimForeground => Some(dim(self.term_fg)),
                NamedColor::Background => {
                    if is_fg {
                        Some(self.term_bg)
                    } else {
                        None
                    }
                }
                NamedColor::Cursor => Some(self.cursor_color),
                NamedColor::DimBlack => Some(dim(self.ansi_palette[0])),
                NamedColor::DimRed => Some(dim(self.ansi_palette[1])),
                NamedColor::DimGreen => Some(dim(self.ansi_palette[2])),
                NamedColor::DimYellow => Some(dim(self.ansi_palette[3])),
                NamedColor::DimBlue => Some(dim(self.ansi_palette[4])),
                NamedColor::DimMagenta => Some(dim(self.ansi_palette[5])),
                NamedColor::DimCyan => Some(dim(self.ansi_palette[6])),
                NamedColor::DimWhite => Some(dim(self.ansi_palette[7])),
                NamedColor::Black
                | NamedColor::Red
                | NamedColor::Green
                | NamedColor::Yellow
                | NamedColor::Blue
                | NamedColor::Magenta
                | NamedColor::Cyan
                | NamedColor::White
                | NamedColor::BrightBlack
                | NamedColor::BrightRed
                | NamedColor::BrightGreen
                | NamedColor::BrightYellow
                | NamedColor::BrightBlue
                | NamedColor::BrightMagenta
                | NamedColor::BrightCyan
                | NamedColor::BrightWhite => {
                    let mut idx = named as usize;
                    if is_fg && self.bold_is_bright && flags.contains(Flags::BOLD) && idx < 8 {
                        idx += 8;
                    }
                    let c = self.ansi_palette[idx.min(15)];
                    if is_fg && flags.contains(Flags::DIM) {
                        Some(dim(c))
                    } else {
                        Some(c)
                    }
                }
            },
            Color::Indexed(idx) => {
                let c = if (idx as usize) < 16 {
                    self.ansi_palette[idx as usize]
                } else {
                    adjust_hsla(self.indexed_color(idx), &self.color_adjustments)
                };
                if is_fg && flags.contains(Flags::DIM) {
                    Some(dim(c))
                } else {
                    Some(c)
                }
            }
            Color::Spec(rgb) => {
                let raw: Hsla = Rgba {
                    r: rgb.r as f32 / 255.0,
                    g: rgb.g as f32 / 255.0,
                    b: rgb.b as f32 / 255.0,
                    a: 1.0,
                }
                .into();
                let c = adjust_hsla(raw, &self.color_adjustments);
                if is_fg && flags.contains(Flags::DIM) {
                    Some(dim(c))
                } else {
                    Some(c)
                }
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
        let ch = |v: u8| {
            if v == 0 {
                0.0
            } else {
                (55 + v as u16 * 40) as f32 / 255.0
            }
        };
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
    pub settings: Arc<AppSettings>,
    pub tokens: ThemeTokens,
}

impl Global for AppThemeState {}

impl AppThemeState {
    pub fn new(settings: AppSettings, cx: &App) -> Self {
        let tokens = ThemeTokens::from_settings(&settings, cx);
        Self {
            settings: Arc::new(settings),
            tokens,
        }
    }

    pub fn set_state_arc(&mut self, settings: Arc<AppSettings>, tokens: ThemeTokens) {
        self.settings = settings;
        self.tokens = tokens;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::Rgb;

    fn sample_tokens(adj: ColorAdjustments) -> ThemeTokens {
        let pack = theme_pack_by_id("obsidian-liquid");
        let mut ansi_palette = [Hsla::transparent_black(); 16];
        for (i, &hex) in pack.ansi.iter().enumerate() {
            ansi_palette[i] = adjust_hsla(rgb_hex(hex), &adj);
        }
        let term_bg = adjust_hsla(rgb_hex(pack.term_bg), &adj);
        let term_fg = adjust_hsla(rgb_hex(pack.term_fg), &adj);
        ThemeTokens {
            window_bg: term_bg,
            rail_bg: term_bg,
            pill_bg: term_bg,
            pill_border: Hsla::white().opacity(0.15),
            taskbar_bg: term_bg,
            taskbar_border: Hsla::white().opacity(0.11),
            pane_bg: term_bg,
            pane_header_bg: term_bg,
            pane_border: Hsla::white().opacity(0.08),
            surface_dialog: term_bg,
            surface_raised: mix_hsla(term_bg, Hsla::white(), 0.05),
            surface_sunken: mix_hsla(term_bg, Hsla::black(), 0.24),
            code_bg: mix_hsla(term_bg, Hsla::white(), 0.04),
            diff_add_bg: ansi_palette[2].opacity(0.16),
            diff_add_fg: ansi_palette[2],
            diff_del_bg: ansi_palette[1].opacity(0.16),
            diff_del_fg: ansi_palette[1],
            border_subtle: Hsla::white().opacity(0.08),
            border_strong: Hsla::white().opacity(0.16),
            hover_bg: Hsla::white().opacity(0.06),
            active_bg: Hsla::white().opacity(0.10),
            text: term_fg,
            text_muted: mix_hsla(term_fg, term_bg, 0.34),
            text_faint: mix_hsla(term_fg, term_bg, 0.45),
            accent: rgb_hex(pack.accent_rgb()),
            success: ansi_palette[2],
            warning: ansi_palette[3],
            danger: ansi_palette[1],
            info: ansi_palette[4],
            term_fg,
            term_bg,
            cursor_color: adjust_hsla(rgb_hex(pack.cursor_rgb), &adj),
            selection_bg: adjust_hsla(rgb_hex(pack.selection_rgb), &adj).opacity(0.30),
            search_match_bg: ansi_palette[3].opacity(0.28),
            search_active_bg: ansi_palette[3].opacity(0.68),
            ansi_palette,
            color_adjustments: adj,
            bold_is_bright: true,
            unfocused_pane_opacity: 0.92,
            font_family: SharedString::from(UI_FONT_MONO),
            nerd_font_fallbacks: None,
            font_size: gpui_kit::px(13.0),
            line_height_multiplier: 1.28,
            pane_padding: gpui_kit::px(12.0),
            pane_padding_y: gpui_kit::px(12.0),
            pane_margin: gpui_kit::px(0.0),
            pane_radius: gpui_kit::px(0.0),
            row_height: gpui_kit::px(28.0),
            ui_sans: SharedString::from(UI_FONT_SANS),
            ui_mono: SharedString::from(UI_FONT_MONO),
            is_dark: true,
        }
    }

    #[test]
    fn surface_alphas_match_slider_percentages_monotonically_without_cliffs() {
        for mat in [WindowMaterial::LiquidGlass, WindowMaterial::Clear] {
            let (win_80, rail_80, pane_80, pill_80) = compute_surface_alphas(mat, 0.80, 0.85);
            assert_eq!(win_80, 0.0);
            assert!((rail_80 - 0.80).abs() < 1e-5);
            assert!((pane_80 - 0.85).abs() < 1e-5);
            assert!(pill_80 >= 0.80 && pill_80 <= 1.0);

            let (_, _, _, pill_20) = compute_surface_alphas(mat, 0.20, 0.50);
            assert!((pill_20 - 0.38).abs() < 1e-5);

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

    #[test]
    fn dim_named_colors_and_flags_blend_toward_bg_and_never_dim_backgrounds() {
        let tokens = sample_tokens(ColorAdjustments::default());

        // NamedColor::DimRed must resolve to dimmed ansi[1], NOT BrightWhite (ansi[15]).
        let dim_red = tokens
            .resolve_color(Color::Named(NamedColor::DimRed), Flags::empty(), true)
            .unwrap();
        let expected_dim_red = mix_hsla(tokens.ansi_palette[1], tokens.term_bg, 0.36);
        let bright_white = tokens.ansi_palette[15];
        let r_actual: Rgba = dim_red.into();
        let r_expected: Rgba = expected_dim_red.into();
        let r_bw: Rgba = bright_white.into();
        assert!((r_actual.r - r_expected.r).abs() < 1e-4);
        assert!((r_actual.g - r_expected.g).abs() < 1e-4);
        assert!((r_actual.b - r_expected.b).abs() < 1e-4);
        assert!((r_actual.a - 1.0).abs() < 1e-4, "dim text must stay opaque (no desktop alpha bleed)");
        assert!((r_actual.b - r_bw.b).abs() > 0.2, "DimRed must not clamp to BrightWhite");

        // Flags::DIM on foreground blends toward term_bg; on background cells it must NOT dim!
        let fg_dim = tokens
            .resolve_color(Color::Named(NamedColor::Foreground), Flags::DIM, true)
            .unwrap();
        let expected_fg_dim = mix_hsla(tokens.term_fg, tokens.term_bg, 0.36);
        let fg_a: Rgba = fg_dim.into();
        let fg_e: Rgba = expected_fg_dim.into();
        assert!((fg_a.r - fg_e.r).abs() < 1e-4);
        assert!((fg_a.a - 1.0).abs() < 1e-4);

        let bg_with_dim = tokens
            .resolve_color(Color::Named(NamedColor::Red), Flags::DIM, false)
            .unwrap();
        let bg_plain = tokens
            .resolve_color(Color::Named(NamedColor::Red), Flags::empty(), false)
            .unwrap();
        let ra: Rgba = bg_with_dim.into();
        let rb: Rgba = bg_plain.into();
        assert!((ra.r - rb.r).abs() < 1e-5);
        assert!((ra.g - rb.g).abs() < 1e-5);
        assert!((ra.b - rb.b).abs() < 1e-5);
        assert!((ra.a - 1.0).abs() < 1e-5);
    }

    #[test]
    fn adjust_hsla_applies_to_indexed_and_spec_colors_and_grayscale_saturation() {
        let mut gray_adj = ColorAdjustments::default();
        gray_adj.saturation = -1.0;

        let tokens = sample_tokens(gray_adj);

        // Color::Indexed(196) is vivid red (#ff0000); saturation = -1.0 must produce grayscale.
        let idx_196 = tokens
            .resolve_color(Color::Indexed(196), Flags::empty(), true)
            .unwrap();
        assert!(idx_196.s < 1e-4, "Indexed(196) expected grayscale s=0, got s={}", idx_196.s);

        // Color::Spec(Rgb) must also receive color calibration.
        let spec_blue = tokens
            .resolve_color(
                Color::Spec(Rgb {
                    r: 30,
                    g: 120,
                    b: 255,
                }),
                Flags::empty(),
                true,
            )
            .unwrap();
        assert!(spec_blue.s < 1e-4, "Spec RGB expected grayscale s=0, got s={}", spec_blue.s);

        // Verify brightness bounds reach strong shift (~+0.28 at +0.35).
        let mut bright_adj = ColorAdjustments::default();
        bright_adj.brightness = 0.35;
        let mid_gray = rgb_hex(0x808080);
        let brightened = adjust_hsla(mid_gray, &bright_adj);
        assert!(
            brightened.l - mid_gray.l >= 0.25,
            "expected strong brightness shift, got delta={}",
            brightened.l - mid_gray.l
        );
    }

    #[test]
    fn parses_ghostty_alacritty_and_omp_themes_accurately() {
        let ghostty = r#"
            # Tokyo Night Ghostty
            background = #1a1b26
            foreground = #c0caf5
            cursor-color = #c0caf5
            selection-background = #283457
            palette = 0=#15161e
            palette = 1=#f7768e
            palette = 2=#9ece6a
            palette = 4=#7aa2f7
            palette = 15=#c0caf5
        "#;
        let g = parse_ghostty_theme("tokyo-night", ghostty).expect("ghostty should parse");
        assert_eq!(g.id, "tokyo-night");
        assert_eq!(g.source, ThemeSource::Imported);
        assert_eq!(g.appearance, AppearanceMode::Dark);
        assert_eq!(g.term_bg, 0x1a1b26);
        assert_eq!(g.term_fg, 0xc0caf5);
        assert_eq!(g.cursor_rgb, 0xc0caf5);
        assert_eq!(g.selection_rgb, 0x283457);
        assert_eq!(g.ansi[0], 0x15161e);
        assert_eq!(g.ansi[1], 0xf7768e);
        assert_eq!(g.ansi[2], 0x9ece6a);
        assert_eq!(g.ansi[4], 0x7aa2f7);
        assert_eq!(g.ansi[15], 0xc0caf5);

        let alacritty = r##"
            # Alacritty light theme
            [colors.primary]
            background = '#eff1f5' # latte base
            foreground = '#4c4f69'

            [colors.cursor]
            cursor = '#dc8a78'

            [colors.selection]
            text = 'CellForeground'
            background = '#acb0be'

            [colors.normal]
            black = '#5c5f77'
            red = '#d20f39'
            green = '#40a02b'
            yellow = '#df8e1d'
            blue = '#1e66f5'
            magenta = '#ea76cb'
            cyan = '#179299'
            white = '#acb0be'

            [colors.bright]
            black = '#6c6f85'
            white = '#4c4f69'
        "##;
        let a = parse_alacritty_toml_theme("Catppuccin Latte", alacritty)
            .expect("alacritty toml should parse");
        assert_eq!(a.id, "catppuccin-latte");
        assert_eq!(a.appearance, AppearanceMode::Light);
        assert_eq!(a.term_bg, 0xeff1f5);
        assert_eq!(a.term_fg, 0x4c4f69);
        assert_eq!(a.cursor_rgb, 0xdc8a78);
        assert_eq!(a.selection_rgb, 0xacb0be);
        assert_eq!(a.ansi[1], 0xd20f39);
        assert_eq!(a.ansi[4], 0x1e66f5);
        assert_eq!(a.ansi[8], 0x6c6f85);
        assert_eq!(a.ansi[15], 0x4c4f69);

        let omp = r##"{
            "name": "Cyber Dusk",
            "vars": {
                "bg": "#12101a",
                "fg": "#e8e4f5",
                "indigo": "#7c8aff",
                "mint": "#50fa7b",
                "rose": "#ff5577",
                "gold": "#f1fa8c",
                "slate": "#626080"
            },
            "colors": {
                "bg": "bg",
                "fg": "fg",
                "accent": "indigo",
                "success": "mint",
                "error": "rose",
                "warning": "gold",
                "muted": "slate",
                "selectedBg": "#2a2442"
            }
        }"##;
        let o = parse_omp_theme_json("cyber-dusk", omp).expect("omp json should parse");
        assert_eq!(o.id, "cyber-dusk");
        assert_eq!(o.name, "Cyber Dusk");
        assert_eq!(o.source, ThemeSource::Omp);
        assert_eq!(o.appearance, AppearanceMode::Dark);
        assert_eq!(o.term_bg, 0x12101a);
        assert_eq!(o.term_fg, 0xe8e4f5);
        assert_eq!(o.accent_rgb, 0x7c8aff);
        assert_eq!(o.selection_rgb, 0x2a2442);
        assert_eq!(o.ansi[1], 0xff5577);
        assert_eq!(o.ansi[2], 0x50fa7b);
        assert_eq!(o.ansi[3], 0xf1fa8c);
        assert_eq!(o.ansi[4], 0x7c8aff);
        assert_eq!(o.ansi[8], 0x626080);
    }

    #[test]
    fn active_design_schema_id_tracks_live_settings_dynamically() {
        for schema in DESIGN_SCHEMAS {
            let mut s = AppSettings::default();
            schema.apply_to(&mut s);
            assert_eq!(
                active_design_schema_id(&s),
                Some(schema.id),
                "schema {} should match immediately after apply_to",
                schema.id
            );

            // Mutating pane radius invalidates the active preset match.
            s.pane_radius = if s.pane_radius > 5.0 { 0.0 } else { 18.0 };
            assert_ne!(active_design_schema_id(&s), Some(schema.id));
        }

        let mut s = AppSettings::default();
        design_schema_by_id("arc-studio").unwrap().apply_to(&mut s);
        assert_eq!(active_design_schema_id(&s), Some("arc-studio"));
        s.theme_dark = "tokyo-night".to_string();
        assert_eq!(active_design_schema_id(&s), None);
    }

    #[test]
    fn smart_font_discovery_honors_installed_requested_font_and_nerd_fallbacks() {
        let installed: Vec<String> = vec![
            "Apple Symbols",
            "Geist Mono",
            "JetBrainsMono Nerd Font Mono",
            "Menlo",
            "SF Mono",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // When Geist Mono IS installed, use it directly instead of hardcoding Menlo!
        assert_eq!(
            resolve_mono_font_family_in("Geist Mono", &installed).as_ref(),
            "Geist Mono"
        );
        // When requested font is NOT installed, fall back to SF Mono -> Menlo.
        assert_eq!(
            resolve_mono_font_family_in("Missing Font", &installed).as_ref(),
            "SF Mono"
        );

        let fallbacks = detected_nerd_font_fallbacks_in(&installed).expect("nerd fallbacks");
        assert_eq!(
            fallbacks.fallback_list(),
            &["JetBrainsMono Nerd Font Mono", "Apple Symbols"]
        );
    }

    #[test]
    fn font_picker_catalog_lists_installed_mono_curated_and_all_system_fonts() {
        let installed: Vec<String> = vec![
            ".Aqua Kana",
            "Avenir Next",
            "CustomCodePro Mono",
            "Inter",
            "Menlo",
            "SF Mono",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // Monospace filter: installed mono fonts first (including custom auto-detected ones),
        // then popular curated coding fonts (50+ total entries).
        let mono = font_picker_entries_in(&installed, FontPickerFilter::Monospace, "");
        assert!(mono.len() >= 50, "expected >= 50 coding fonts, got {}", mono.len());
        assert_eq!(mono[0].family, "SF Mono");
        assert!(mono[0].installed);
        assert_eq!(mono[1].family, "Menlo");
        assert!(mono[1].installed);
        assert_eq!(mono[2].family, "CustomCodePro Mono");
        assert!(mono[2].installed);
        // Uninstalled curated fonts include Homebrew cask hints.
        let jb = mono.iter().find(|e| e.family == "JetBrains Mono").unwrap();
        assert!(!jb.installed);
        assert_eq!(jb.brew_cask, Some("font-jetbrains-mono"));

        // Search filters across both family and note.
        let nerd = font_picker_entries_in(&installed, FontPickerFilter::Monospace, "nerd");
        assert!(nerd.len() >= 6);
        assert!(nerd.iter().all(|e| {
            e.family.to_ascii_lowercase().contains("nerd")
                || e.note.to_ascii_lowercase().contains("nerd")
        }));

        // AllInstalled hides dot-prefixed macOS internal fonts and shows proportional fonts too.
        let all = font_picker_entries_in(&installed, FontPickerFilter::AllInstalled, "");
        assert!(!all.iter().any(|e| e.family.starts_with('.')));
        assert!(all.iter().any(|e| e.family == "Avenir Next"));
        assert!(all.iter().any(|e| e.family == "Inter"));
    }

    #[test]
    fn wallpaper_decoder_loads_and_downscales_oversized_images() {
        let dir = std::env::temp_dir().join(format!("termemu-wp-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        // 1. Small 8x4 PNG passes through at exact dimensions with RGBA->BGRA swizzle.
        let mut small_rgba = vec![0u8; 8 * 4 * 4];
        for px in small_rgba.chunks_exact_mut(4) {
            px[0] = 0x10; // R
            px[1] = 0x80; // G
            px[2] = 0xF0; // B
            px[3] = 0xFF; // A
        }
        let small_path = dir.join("small.png");
        fs::write(&small_path, encode_rgba_png(8, 4, &small_rgba)).unwrap();
        let small_img = decode_wallpaper_render_image(&small_path).unwrap();
        assert_eq!(small_img.size(0).width.0, 8);
        assert_eq!(small_img.size(0).height.0, 4);
        assert_eq!(small_img.frame_count(), 1);
        let bgra = small_img.as_bytes(0).unwrap();
        assert_eq!(&bgra[0..4], &[0xF0, 0x80, 0x10, 0xFF]);

        // 2. Oversized 3000x2000 PNG downscales preserving 3:2 aspect ratio to 2400x1600.
        let mut large_rgba = vec![0u8; 3000 * 2000 * 4];
        for px in large_rgba.chunks_exact_mut(4) {
            px[0] = 0x20;
            px[1] = 0x60;
            px[2] = 0xC0;
            px[3] = 0xFF;
        }
        let large_path = dir.join("large.png");
        fs::write(&large_path, encode_rgba_png(3000, 2000, &large_rgba)).unwrap();
        let large_img = decode_wallpaper_render_image(&large_path).unwrap();
        assert_eq!(large_img.size(0).width.0, 2400);
        assert_eq!(large_img.size(0).height.0, 1600);
        assert_eq!(large_img.frame_count(), 1);
        let bgra_large = large_img.as_bytes(0).unwrap();
        assert_eq!(&bgra_large[0..4], &[0xC0, 0x60, 0x20, 0xFF]);

        let _ = fs::remove_dir_all(&dir);
    }
}
