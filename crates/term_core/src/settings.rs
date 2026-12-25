use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_APP_ZOOM: f32 = 1.0;
pub const MIN_APP_ZOOM: f32 = 0.75;
pub const MAX_APP_ZOOM: f32 = 1.60;

fn default_true() -> bool {
    true
}

/// The 4 first-class window chrome layouts in `term-emu` (`⌃⌘L` cycles them smoothly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    /// Left translucent vertical rail with tabs, Files, and Settings; zero top bar.
    #[default]
    Rail,
    /// Floating centered top glass capsule pill over a full-bleed terminal canvas.
    Float,
    /// Compact unified top tab bar + inset rounded terminal canvas + side Files panel.
    Studio,
    /// Full-bleed terminal canvas with a floating bottom glass dock pill + quick command bar.
    Dock,
}

impl LayoutMode {
    pub const ALL: &[Self] = &[Self::Rail, Self::Float, Self::Studio, Self::Dock];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rail => "Rail",
            Self::Float => "Float",
            Self::Studio => "Studio",
            Self::Dock => "Dock",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Rail => "Translucent left rail for tabs & quick actions with full-height terminal.",
            Self::Float => "Floating top glass island pill over a pure edge-to-edge terminal.",
            Self::Studio => "Classic unified top tab bar with an inset rounded terminal canvas.",
            Self::Dock => "Floating bottom glass dock with active tab pill and command bar.",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Rail => Self::Float,
            Self::Float => Self::Studio,
            Self::Studio => Self::Dock,
            Self::Dock => Self::Rail,
        }
    }
}

/// Window surface material preset controlling native macOS vibrancy vs solid surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowMaterial {
    LiquidGlass,
    #[default]
    Clear,
    Solid,
}

impl WindowMaterial {
    pub const ALL: &[Self] = &[Self::LiquidGlass, Self::Clear, Self::Solid];

    pub fn label(self) -> &'static str {
        match self {
            Self::LiquidGlass => "Liquid Glass",
            Self::Clear => "Clear",
            Self::Solid => "Solid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyleSetting {
    #[default]
    Block,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BellBehavior {
    #[default]
    VisualFlash,
    BadgeOnly,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseOnExit {
    KeepOpen,
    #[default]
    CloseIfClean,
    AlwaysClose,
}

/// Real-time display color adjustments applied across chrome, glass tint, and ANSI colors.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorAdjustments {
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub warmth: f32,
}

impl Default for ColorAdjustments {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            warmth: 0.0,
        }
    }
}

impl ColorAdjustments {
    pub fn is_default(&self) -> bool {
        self.brightness.abs() <= 0.001
            && self.contrast.abs() <= 0.001
            && (self.gamma - 1.0).abs() <= 0.005
            && self.saturation.abs() <= 0.001
            && self.vibrance.abs() <= 0.001
            && self.warmth.abs() <= 0.001
    }

    pub fn clamp(&mut self) {
        let fix = |v: f32, min: f32, max: f32, fallback: f32| {
            let safe = if v.is_finite() { v } else { fallback };
            (safe.clamp(min, max) * 100.0).round() / 100.0
        };
        self.brightness = fix(self.brightness, -0.30, 0.30, 0.0);
        self.contrast = fix(self.contrast, -0.30, 0.40, 0.0);
        self.gamma = fix(self.gamma, 0.70, 1.40, 1.0);
        self.saturation = fix(self.saturation, -0.50, 0.50, 0.0);
        self.vibrance = fix(self.vibrance, -0.50, 0.50, 0.0);
        self.warmth = fix(self.warmth, -0.30, 0.30, 0.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    // Layout & Interface Style
    pub layout: LayoutMode,
    pub window_material: WindowMaterial,
    pub appearance_mode: AppearanceMode,
    pub theme_id: String,
    pub design_schema_id: String,
    pub color_adjustments: ColorAdjustments,
    pub window_opacity: f32,
    pub pane_opacity: f32,
    pub unfocused_pane_opacity: f32,
    pub pane_radius: f32,
    pub pane_padding: f32,
    #[serde(default)]
    pub rounded_panes: bool,
    pub ui_density: UiDensity,
    pub app_zoom: f32,
    #[serde(default)]
    pub reduce_motion: bool,

    // Terminal Typography & Behavior
    pub font_family: String,
    pub font_size: f32,
    pub line_height_multiplier: f32,
    #[serde(default = "default_true")]
    pub bold_is_bright: bool,
    pub cursor_shape: CursorStyleSetting,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    #[serde(default = "default_true")]
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    #[serde(default = "default_true")]
    pub confirm_multiline_paste: bool,
    #[serde(default = "default_true")]
    pub scroll_to_bottom_on_input: bool,
    pub bell_behavior: BellBehavior,
    pub close_on_exit: CloseOnExit,
    pub default_shell: Option<String>,

    // Files & Viewer Side Panel
    pub show_hidden_files: bool,
    pub files_panel_width: f32,
    pub viewer_panel_width: f32,
    #[serde(default = "default_true")]
    pub viewer_line_numbers: bool,
    pub viewer_font_size: f32,

    // Updates
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            layout: LayoutMode::Rail,
            window_material: WindowMaterial::LiquidGlass,
            appearance_mode: AppearanceMode::Dark,
            theme_id: "obsidian-liquid".to_string(),
            design_schema_id: "arc-studio".to_string(),
            color_adjustments: ColorAdjustments::default(),
            window_opacity: 0.80,
            pane_opacity: 0.88,
            unfocused_pane_opacity: 0.92,
            pane_radius: 9.0,
            pane_padding: 12.0,
            rounded_panes: false,
            ui_density: UiDensity::Comfortable,
            app_zoom: DEFAULT_APP_ZOOM,
            reduce_motion: false,
            font_family: "Geist Mono".to_string(),
            font_size: 13.0,
            line_height_multiplier: 1.28,
            bold_is_bright: true,
            cursor_shape: CursorStyleSetting::Block,
            cursor_blink: false,
            scrollback_lines: 10_000,
            option_as_meta: true,
            copy_on_select: false,
            confirm_multiline_paste: true,
            scroll_to_bottom_on_input: true,
            bell_behavior: BellBehavior::VisualFlash,
            close_on_exit: CloseOnExit::CloseIfClean,
            default_shell: None,
            show_hidden_files: false,
            files_panel_width: 224.0,
            viewer_panel_width: 460.0,
            viewer_line_numbers: true,
            viewer_font_size: 12.0,
            auto_check_updates: true,
        }
    }
}

impl AppSettings {
    pub fn clamp(&mut self) {
        self.color_adjustments.clamp();
        if self.theme_id.trim().is_empty() {
            self.theme_id = "obsidian-liquid".to_string();
        }
        self.window_opacity = self.window_opacity.clamp(0.20, 1.0);
        self.pane_opacity = self.pane_opacity.clamp(0.10, 1.0);
        self.unfocused_pane_opacity = self.unfocused_pane_opacity.clamp(0.50, 1.0);
        self.pane_radius = self.pane_radius.clamp(0.0, 20.0);
        self.pane_padding = self.pane_padding.clamp(4.0, 32.0);
        if !self.app_zoom.is_finite() {
            self.app_zoom = DEFAULT_APP_ZOOM;
        }
        self.app_zoom = (self.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM) * 100.0).round() / 100.0;
        self.font_size = self.font_size.clamp(9.0, 26.0);
        self.line_height_multiplier = self.line_height_multiplier.clamp(1.0, 1.8);
        self.scrollback_lines = self.scrollback_lines.clamp(500, 200_000);
        self.files_panel_width = self.files_panel_width.clamp(170.0, 420.0);
        self.viewer_panel_width = self.viewer_panel_width.clamp(280.0, 900.0);
        self.viewer_font_size = self.viewer_font_size.clamp(10.0, 22.0);
        if let Some(shell) = &self.default_shell {
            let trimmed = shell.trim();
            if trimmed.is_empty() {
                self.default_shell = None;
            } else if trimmed.len() != shell.len() {
                self.default_shell = Some(trimmed.to_string());
            }
        }
    }
}

pub fn default_settings_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("settings.json"))
}

pub fn load_settings(path: &Path) -> Result<AppSettings> {
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read settings {}", path.display()))?;
    let mut settings: AppSettings = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse settings {}", path.display()))?;
    settings.clamp();
    Ok(settings)
}

pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create settings dir {}", parent.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(settings).context("failed to serialize settings")?;
    fs::write(&tmp, json).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to move settings into {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_mode_cycles_all_four_cleanly() {
        assert_eq!(LayoutMode::ALL.len(), 4);
        assert_eq!(LayoutMode::Rail.next(), LayoutMode::Float);
        assert_eq!(LayoutMode::Float.next(), LayoutMode::Studio);
        assert_eq!(LayoutMode::Studio.next(), LayoutMode::Dock);
        assert_eq!(LayoutMode::Dock.next(), LayoutMode::Rail);
    }

    #[test]
    fn settings_roundtrip_and_clamp_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut s = AppSettings::default();
        s.layout = LayoutMode::Dock;
        s.window_material = WindowMaterial::LiquidGlass;
        s.color_adjustments.brightness = 0.99;
        s.color_adjustments.gamma = 0.10;
        s.font_size = 100.0;
        s.clamp();
        assert_eq!(s.color_adjustments.brightness, 0.30);
        assert_eq!(s.color_adjustments.gamma, 0.70);
        assert_eq!(s.font_size, 26.0);

        save_settings(&path, &s).unwrap();
        let loaded = load_settings(&path).unwrap();
        assert_eq!(loaded, s);
    }
}
