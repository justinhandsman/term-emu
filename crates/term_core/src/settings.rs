use crate::prompt_render::write_native_prompt_config;
use crate::terminal::write_native_prompt_env;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_APP_ZOOM: f32 = 1.0;
pub const MIN_APP_ZOOM: f32 = 0.75;
pub const MAX_APP_ZOOM: f32 = 1.60;
pub const DEFAULT_CHROME_CONTRAST: f32 = 1.0;
pub const MIN_CHROME_CONTRAST: f32 = 0.70;
pub const MAX_CHROME_CONTRAST: f32 = 1.40;
pub const DEFAULT_RAIL_WIDTH: f32 = 228.0;
pub const MIN_RAIL_WIDTH: f32 = 160.0;
pub const MAX_RAIL_WIDTH: f32 = 380.0;
pub const DEFAULT_SEMANTIC_ESCAPE_CHARS: &str = ",│`|:\"' ()[]{}<>\t";

#[inline]
fn clamp_finite(v: f32, default: f32, lo: f32, hi: f32) -> f32 {
    let safe = if v.is_finite() { v } else { default };
    safe.clamp(lo, hi)
}

fn default_true() -> bool {
    true
}

fn default_chrome_contrast() -> f32 {
    DEFAULT_CHROME_CONTRAST
}

fn default_rail_width() -> f32 {
    DEFAULT_RAIL_WIDTH
}

fn default_theme_dark() -> String {
    "obsidian-liquid".to_string()
}

fn default_theme_light() -> String {
    "alabaster-paper".to_string()
}

fn default_pane_padding_y() -> f32 {
    12.0
}

fn default_scroll_speed_percent() -> u16 {
    100
}

fn default_semantic_escape_chars() -> String {
    DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string()
}

fn default_editor_tab_size() -> u8 {
    4
}

fn default_prompt_left_segments() -> Vec<PromptSegment> {
    vec![
        PromptSegment::OsIcon,
        PromptSegment::Directory,
        PromptSegment::Git,
        PromptSegment::CommandDuration,
    ]
}

fn default_prompt_right_segments() -> Vec<PromptSegment> {
    vec![
        PromptSegment::ExitStatus,
        PromptSegment::NodeVersion,
        PromptSegment::Context,
        PromptSegment::Clock,
    ]
}

/// The 5 first-class window chrome layouts in `term-emu` (`⌃⌘L` cycles them smoothly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    /// Translucent vertical rail (left or right) for tabs & quick actions with full-height canvas.
    #[default]
    #[serde(alias = "edge")]
    Rail,
    /// Floating centered top glass capsule pill over a full-bleed canvas.
    Float,
    /// Compact unified top tab bar + inset rounded canvas + side Files panel.
    #[serde(alias = "deck")]
    Studio,
    /// Full-bleed canvas with a fixed bottom glass taskbar.
    Dock,
    /// Razor-thin 26px tmux-style monochrome bottom statusbar with numbered tabs.
    #[serde(alias = "zen")]
    Focus,
}

impl LayoutMode {
    pub const ALL: &[Self] = &[
        Self::Rail,
        Self::Float,
        Self::Studio,
        Self::Dock,
        Self::Focus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rail => "Rail",
            Self::Float => "Float",
            Self::Studio => "Studio",
            Self::Dock => "Dock",
            Self::Focus => "Focus",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Rail => "Translucent vertical sidebar on the left or right.",
            Self::Float => "Floating top glass island over a full-bleed canvas.",
            Self::Studio => "Unified top tab bar with an inset workspace canvas.",
            Self::Dock => "Fixed bottom glass taskbar with centered tabs.",
            Self::Focus => "Minimal 26px tmux-style bottom statusbar.",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Rail => Self::Float,
            Self::Float => Self::Studio,
            Self::Studio => Self::Dock,
            Self::Dock => Self::Focus,
            Self::Focus => Self::Rail,
        }
    }
}

/// Which edge the translucent Rail sidebar anchors to when `LayoutMode::Rail` is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RailSide {
    #[default]
    Left,
    Right,
}

impl RailSide {
    pub const ALL: &[Self] = &[Self::Left, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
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
    #[serde(rename = "system")]
    System,
}

impl AppearanceMode {
    pub const ALL: &[Self] = &[Self::Dark, Self::Light, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => "System",
        }
    }

    pub fn is_dark(self, os_is_dark: bool) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => os_is_dark,
        }
    }
}

/// Scaling mode for an optional window background wallpaper image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundFit {
    #[default]
    #[serde(alias = "tile")]
    Cover,
    Contain,
}

impl BackgroundFit {
    pub const ALL: &[Self] = &[Self::Cover, Self::Contain];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cover => "Cover",
            Self::Contain => "Contain",
        }
    }
}

/// Optional background wallpaper image rendered beneath translucent terminal panes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundImageSettings {
    pub path: String,
    pub opacity: f32,
    pub scrim: f32,
    pub fit: BackgroundFit,
}

impl Default for BackgroundImageSettings {
    fn default() -> Self {
        Self {
            path: String::new(),
            opacity: 0.24,
            scrim: 0.50,
            fit: BackgroundFit::Cover,
        }
    }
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
    #[serde(rename = "soft_block")]
    SoftBlock,
    Beam,
    Underline,
}

impl CursorStyleSetting {
    pub const ALL: &[Self] = &[Self::Block, Self::SoftBlock, Self::Beam, Self::Underline];

    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "Block",
            Self::SoftBlock => "Soft Block",
            Self::Beam => "Beam",
            Self::Underline => "Underline",
        }
    }
}

/// Mouse pointer style over terminal grids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PointerShape {
    #[default]
    #[serde(alias = "ibeam")]
    IBeam,
    Arrow,
}

impl PointerShape {
    pub const ALL: &[Self] = &[Self::IBeam, Self::Arrow];

    pub fn label(self) -> &'static str {
        match self {
            Self::IBeam => "I-Beam",
            Self::Arrow => "Arrow",
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    #[default]
    ThemeDefault,
    Lavender,
    Sky,
    Emerald,
    Amber,
    Rose,
    Coral,
    Cyan,
    Mono,
}

impl AccentPreset {
    pub const ALL: &[Self] = &[
        Self::ThemeDefault,
        Self::Lavender,
        Self::Sky,
        Self::Emerald,
        Self::Amber,
        Self::Rose,
        Self::Coral,
        Self::Cyan,
        Self::Mono,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ThemeDefault => "Theme",
            Self::Lavender => "Lavender",
            Self::Sky => "Sky",
            Self::Emerald => "Emerald",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
            Self::Coral => "Coral",
            Self::Cyan => "Cyan",
            Self::Mono => "Mono",
        }
    }

    pub fn swatch_rgb(self) -> Option<u32> {
        match self {
            Self::ThemeDefault => None,
            Self::Lavender => Some(0xA78BFA),
            Self::Sky => Some(0x38BDF8),
            Self::Emerald => Some(0x34D399),
            Self::Amber => Some(0xFBBF24),
            Self::Rose => Some(0xFB7185),
            Self::Coral => Some(0xF97316),
            Self::Cyan => Some(0x22D3EE),
            Self::Mono => Some(0xCBD5E1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScrollbarVisibility {
    #[default]
    Automatic,
    Always,
    Never,
}

impl ScrollbarVisibility {
    pub const ALL: &[Self] = &[Self::Automatic, Self::Always, Self::Never];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Auto",
            Self::Always => "Always",
            Self::Never => "Never",
        }
    }
}

/// Keybinding personality for the built-in Code Editor panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EditorKeymap {
    /// Native macOS / IDE direct editing — type and delete immediately.
    #[default]
    Direct,
    /// Modal Vim editing (Normal, Insert, Visual, Visual-Line, and `:w` / `:q` commands).
    Vim,
    /// GNU Emacs navigation, mark selection, kill-ring, and `C-x` chords.
    Emacs,
    /// Selection-first modal Helix editing (`x` line, `w`/`b` word, `d`/`c`/`y`/`p`, `g` goto).
    Helix,
    /// Always-insert Nano bindings (`^O` save, `^K` cut line, `^U` uncut, `^W` find, `^X` close).
    Nano,
}

impl EditorKeymap {
    pub const ALL: &[Self] = &[
        Self::Direct,
        Self::Vim,
        Self::Emacs,
        Self::Helix,
        Self::Nano,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct Edit",
            Self::Vim => "Vim",
            Self::Emacs => "Emacs",
            Self::Helix => "Helix",
            Self::Nano => "Nano",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Direct => "DIRECT",
            Self::Vim => "VIM",
            Self::Emacs => "EMACS",
            Self::Helix => "HELIX",
            Self::Nano => "NANO",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Direct => "Standard macOS & IDE editing — immediate typing, Backspace/Delete, ⌥⌫ word delete, ⌘Z/⇧⌘Z undo.",
            Self::Vim => "Modal Vim editing — hjkl/wbe/0$/gg/G, i/a/o insert, dd/dw/yy/p/x/u, v/V visual, / find, :w :q.",
            Self::Emacs => "GNU Emacs chords — C-f/b/n/p/a/e, M-f/b, C-Space mark, C-d/h/k/w/y kill-ring, C-x C-s save, C-x C-c close.",
            Self::Helix => "Selection-first Helix — hjkl, x line select, w/b/e word select, d/c/y/p, v select, u/U undo/redo, g goto.",
            Self::Nano => "Direct typing with Nano shortcuts — ^O save, ^K cut line, ^U paste, ^W find, ^A/^E line ends, ^X close.",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Direct => Self::Vim,
            Self::Vim => Self::Emacs,
            Self::Emacs => Self::Helix,
            Self::Helix => Self::Nano,
            Self::Nano => Self::Direct,
        }
    }
}

/// Preferred interface when opening or toggling the OMP coding agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentInterfaceMode {
    /// Native TermEmu ACP + MCP graphical frontend backed by `omp --mode acp`.
    #[default]
    AcpFrontend,
    /// Interactive `omp` terminal CLI TUI inside a standard terminal pane.
    CliTerminal,
}

impl AgentInterfaceMode {
    pub const ALL: &[Self] = &[Self::AcpFrontend, Self::CliTerminal];

    pub fn label(self) -> &'static str {
        match self {
            Self::AcpFrontend => "Visual Agent (ACP)",
            Self::CliTerminal => "CLI Terminal",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::AcpFrontend => "ACP",
            Self::CliTerminal => "CLI",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AcpFrontend => "Open TermEmu's translucent Teal Sky editorial UI backed by omp --mode acp, MCP, and LayerFS.",
            Self::CliTerminal => "Launch the interactive omp command-line interface directly inside a terminal pane.",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::AcpFrontend => Self::CliTerminal,
            Self::CliTerminal => Self::AcpFrontend,
        }
    }
}

/// Visual atmospheric backdrop style for the native Agent pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackdropStyle {
    /// Harmonious grainy atmospheric gradient derived directly from the active app color scheme.
    #[default]
    ThemeMatch,
    /// Grainy Riot mesh gradient (#F6E45E, #FA2C15, #172CED, #1A22AC, #130928).
    #[serde(alias = "teal_sky_glow")]
    Riot,
    /// Grainy Under Glow twilight horizon (#F8CBD0, #9C6D9F, #694781, #402E66, #09081A).
    #[serde(alias = "soft_horizon")]
    UnderGlow,
    /// Minimal pure glass surface matching the active TermEmu theme.
    MinimalGlass,
}

impl AgentBackdropStyle {
    pub const ALL: &[Self] = &[
        Self::ThemeMatch,
        Self::Riot,
        Self::UnderGlow,
        Self::MinimalGlass,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ThemeMatch => "Match Theme",
            Self::Riot => "Riot",
            Self::UnderGlow => "Under Glow",
            Self::MinimalGlass => "Minimal Glass",
        }
    }
}

/// Diff presentation style inside Agent edit/write tool cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentDiffViewStyle {
    #[default]
    Unified,
    Split,
    Compact,
}

impl AgentDiffViewStyle {
    pub const ALL: &[Self] = &[Self::Unified, Self::Split, Self::Compact];

    pub fn label(self) -> &'static str {
        match self {
            Self::Unified => "Unified",
            Self::Split => "Split",
            Self::Compact => "Compact",
        }
    }
}

/// Welcome / empty-state hero presentation for the native Agent pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentHeroStyle {
    /// Animated dot-matrix `TermEmu` wordmark with 4 color-coded quick-action cards.
    #[default]
    DotMatrixCards,
    /// Quiet editorial greeting and composer without quick-action cards.
    EditorialMinimal,
    /// Clean translucent glass canvas with only the composer.
    Blank,
}

impl AgentHeroStyle {
    pub const ALL: &[Self] = &[Self::DotMatrixCards, Self::EditorialMinimal, Self::Blank];

    pub fn label(self) -> &'static str {
        match self {
            Self::DotMatrixCards => "Pixel Wordmark",
            Self::EditorialMinimal => "Editorial Minimal",
            Self::Blank => "Clean Blank",
        }
    }
}

/// Maximum readable measure of the Agent transcript and composer column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentTranscriptWidth {
    Focused,
    #[default]
    Balanced,
    Wide,
    Full,
}

impl AgentTranscriptWidth {
    pub const ALL: &[Self] = &[Self::Focused, Self::Balanced, Self::Wide, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Focused => "Focused",
            Self::Balanced => "Balanced",
            Self::Wide => "Wide",
            Self::Full => "Full",
        }
    }

    pub fn max_width_px(self) -> Option<f32> {
        match self {
            Self::Focused => Some(660.0),
            Self::Balanced => Some(780.0),
            Self::Wide => Some(960.0),
            Self::Full => None,
        }
    }
}

/// Vertical rhythm and spacing density inside the Agent transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentDensity {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

impl AgentDensity {
    pub const ALL: &[Self] = &[Self::Compact, Self::Comfortable, Self::Spacious];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
            Self::Spacious => "Spacious",
        }
    }

    pub fn item_gap_px(self) -> f32 {
        match self {
            Self::Compact => 5.5,
            Self::Comfortable => 9.0,
            Self::Spacious => 14.0,
        }
    }

    pub fn line_height(self) -> f32 {
        match self {
            Self::Compact => 1.40,
            Self::Comfortable => 1.52,
            Self::Spacious => 1.65,
        }
    }
}

/// Visual framing of user prompt turns inside the Agent transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentUserBubbleStyle {
    #[default]
    RightPill,
    EditorialLeft,
    MinimalText,
    /// Full-width hairline rules above and below with a `>` terminal prompt prefix.
    ConsoleRule,
}

impl AgentUserBubbleStyle {
    pub const ALL: &[Self] = &[
        Self::RightPill,
        Self::EditorialLeft,
        Self::MinimalText,
        Self::ConsoleRule,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RightPill => "Right Pill",
            Self::EditorialLeft => "Editorial Bar",
            Self::MinimalText => "Minimal",
            Self::ConsoleRule => "Console >",
        }
    }
}

/// Font family style for Agent transcript prose and tool narratives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentFontStyle {
    /// Follows the active `AgentChatStyle` (`Mono` for Console/Notebook, `Sans` otherwise).
    #[default]
    Auto,
    /// Clean proportional sans-serif for Reader/Editorial prose.
    Sans,
    /// Monospace throughout the entire transcript for terminal-native Console reading.
    Mono,
}

impl AgentFontStyle {
    pub const ALL: &[Self] = &[Self::Auto, Self::Sans, Self::Mono];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Sans => "Sans",
            Self::Mono => "Mono",
        }
    }

    pub fn uses_mono(self, chat_style: AgentChatStyle) -> bool {
        match self {
            Self::Auto => matches!(chat_style, AgentChatStyle::Console | AgentChatStyle::Notebook),
            Self::Sans => false,
            Self::Mono => true,
        }
    }
}

/// How thinking / reasoning blocks render inside the Agent transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentThinkingStyle {
    /// Vertical milestone timeline with bold section headings, status dots, and subtle spine.
    #[default]
    Timeline,
    /// Single quiet collapsible italic row.
    CompactRow,
    /// Classic indented italic narrative paragraph.
    Narrative,
    /// Hide reasoning blocks completely for distraction-free reading.
    Hidden,
}

impl AgentThinkingStyle {
    pub const ALL: &[Self] = &[
        Self::Timeline,
        Self::CompactRow,
        Self::Narrative,
        Self::Hidden,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Timeline => "Timeline",
            Self::CompactRow => "Compact",
            Self::Narrative => "Narrative",
            Self::Hidden => "Hidden",
        }
    }
}

/// Visual presentation for tool calls (Grep, Read, Bash, MCP, etc.) in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolVisualStyle {
    /// Rich inline grouped Grep results, line-numbered Read previews, and left-accent Bash blocks.
    #[default]
    RichInline,
    /// Quiet single-line expandable tool rows.
    CompactRows,
    /// Elevated bordered cards for every tool call.
    FramedCards,
    /// Ultra-minimal monochrome log lines.
    Minimal,
}

impl AgentToolVisualStyle {
    pub const ALL: &[Self] = &[
        Self::RichInline,
        Self::CompactRows,
        Self::FramedCards,
        Self::Minimal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RichInline => "Rich Inline",
            Self::CompactRows => "Compact",
            Self::FramedCards => "Framed",
            Self::Minimal => "Minimal",
        }
    }
}

/// How live subagents and background jobs dock above the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentSubagentDockStyle {
    /// Horizontal multi-column Tape cards showing live status, timing, model, and progress bar.
    #[default]
    TapeStrip,
    /// Compact horizontal pill strip above the composer.
    CompactPills,
    /// Hide the subagent dock (subagents stay inspectable inline in the transcript).
    Hidden,
}

impl AgentSubagentDockStyle {
    pub const ALL: &[Self] = &[Self::TapeStrip, Self::CompactPills, Self::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Self::TapeStrip => "Tape Strip",
            Self::CompactPills => "Pills",
            Self::Hidden => "Hidden",
        }
    }
}

/// How context window usage renders near the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentContextBarStyle {
    /// Compact horizontal context gauge + percentage on the status row (`14% · 1M`).
    #[default]
    #[serde(alias = "both")]
    ProgressBar,
    /// Compact circular ring chip with percentage inside the composer toolbar.
    RingChip,
    /// Hide context usage indicators.
    Hidden,
}

impl AgentContextBarStyle {
    pub const ALL: &[Self] = &[Self::ProgressBar, Self::RingChip, Self::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Self::ProgressBar => "Mini Gauge",
            Self::RingChip => "Ring",
            Self::Hidden => "Hidden",
        }
    }
}

/// Bottom telemetry & status bar arrangement around the Agent composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatusBarStyle {
    /// Model, tokens, and cost integrated cleanly inside the composer with a quiet footer below.
    #[default]
    InlineComposer,
    /// Full-width docked bottom status bar (Console View: model, workspace, branch, tokens, cost, toggles).
    DockedFooter,
    /// Ultra-quiet minimal footer chrome.
    Minimal,
}

impl AgentStatusBarStyle {
    pub const ALL: &[Self] = &[Self::InlineComposer, Self::DockedFooter, Self::Minimal];

    pub fn label(self) -> &'static str {
        match self {
            Self::InlineComposer => "Inline",
            Self::DockedFooter => "Docked Bar",
            Self::Minimal => "Minimal",
        }
    }
}

/// Composer container silhouette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentComposerShape {
    #[default]
    FloatingCard,
    /// Full-width edge-to-edge bottom sheet with an upward top drop shadow.
    FullExtended,
    /// Deeply rounded conversational chat-bubble frame.
    ChatBubble,
    DockedFlat,
}

impl AgentComposerShape {
    pub const ALL: &[Self] = &[
        Self::FloatingCard,
        Self::FullExtended,
        Self::ChatBubble,
        Self::DockedFlat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FloatingCard => "Floating Card",
            Self::FullExtended => "Full Extended",
            Self::ChatBubble => "Chat Bubble",
            Self::DockedFlat => "Docked Bar",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::FloatingCard => "Elevated rounded glass card",
            Self::FullExtended => "Edge-to-edge dock with top shadow",
            Self::ChatBubble => "Pill-rounded conversational bubble",
            Self::DockedFlat => "Crisp flat architectural bar",
        }
    }

    pub fn native_radius_px(self) -> f32 {
        match self {
            Self::FloatingCard => 14.0,
            Self::FullExtended => 0.0,
            Self::ChatBubble => 22.0,
            Self::DockedFlat => 6.0,
        }
    }
}

/// Internal arrangement of input and controls inside the Agent chat box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentComposerLayout {
    /// Textarea above, model/mode/actions toolbar below.
    #[default]
    Standard,
    /// Conversational chat-bubble row: input + inline Send button, quiet controls bar below.
    BubbleInline,
    /// Controls header across the top with a hairline divider, writing area & Send below.
    TopToolbar,
}

impl AgentComposerLayout {
    pub const ALL: &[Self] = &[Self::Standard, Self::BubbleInline, Self::TopToolbar];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::BubbleInline => "Chat Bubble",
            Self::TopToolbar => "Top Bar",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Standard => "Input on top, toolbar below",
            Self::BubbleInline => "Inline bubble input & send, slim footer",
            Self::TopToolbar => "Controls header above writing area",
        }
    }
}

/// How completed tool calls render inside the Agent transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolDisplay {
    #[default]
    CompactRows,
    DetailedCards,
}

impl AgentToolDisplay {
    pub const ALL: &[Self] = &[Self::CompactRows, Self::DetailedCards];

    pub fn label(self) -> &'static str {
        match self {
            Self::CompactRows => "Compact Rows",
            Self::DetailedCards => "Framed Cards",
        }
    }
}

fn default_companion_panel_width() -> f32 {
    332.0
}

pub const MIN_AGENT_FONT_SIZE: f32 = 11.5;
pub const MAX_AGENT_FONT_SIZE: f32 = 16.5;

fn default_agent_font_size() -> f32 {
    13.5
}

/// Where a new Agent block opens when invoked from a terminal or shortcut (`⇧⌘A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentOpenPlacement {
    Split,
    /// Takes the tab's only pane when it is an idle shell at its prompt, and splits otherwise.
    #[default]
    Replace,
    NewTab,
}

impl AgentOpenPlacement {
    pub const ALL: &[Self] = &[Self::Split, Self::Replace, Self::NewTab];

    pub fn label(self) -> &'static str {
        match self {
            Self::Split => "Split",
            Self::Replace => "Replace",
            Self::NewTab => "New tab",
        }
    }
}

/// How OMP's conversation transcript reads inside the native Agent pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatStyle {
    /// Clean centered editorial prose column with hairline rules and quiet tools.
    #[default]
    Reader,
    /// Vertical timeline spine of steps, thoughts, and tool milestones.
    Spine,
    /// Full-width monospace terminal-native console transcript look.
    Console,
    /// Asymmetric right/left chat bubbles with role avatars.
    Messenger,
    /// Elevated surface cards per turn with headers and framed tools.
    Studio,
    /// Two-column magazine ledger: left metadata rail and right content.
    SplitColumn,
    /// Jupyter-style `In [n]` / `Out [n]` bordered computation cells.
    Notebook,
    /// Ultra-minimal distraction-free focus with hairline quote bars and zero chrome.
    Zen,
}

impl AgentChatStyle {
    pub const FLAGSHIPS: &[Self] = &[Self::Reader, Self::Console, Self::Zen];

    pub const ALL: &[Self] = &[
        Self::Reader,
        Self::Spine,
        Self::Console,
        Self::Messenger,
        Self::Studio,
        Self::SplitColumn,
        Self::Notebook,
        Self::Zen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Reader => "Reader",
            Self::Spine => "Timeline",
            Self::Console => "Console",
            Self::Messenger => "Dialogue",
            Self::Studio => "Cards",
            Self::SplitColumn => "Ledger",
            Self::Notebook => "Cells",
            Self::Zen => "Whisper",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Self::Reader => "Editorial prose, rich Grep/Bash cards, floating glass composer",
            Self::Spine => "Connected vertical milestone spine & stepped nodes",
            Self::Console => "Full-width monospace stream, > rule prompts, Tape dock & footer bar",
            Self::Messenger => "Asymmetric right/left chat bubbles with role avatars",
            Self::Studio => "Elevated surface cards per turn with headers & framed tools",
            Self::SplitColumn => "Two-column magazine grid: left metadata rail + right content",
            Self::Notebook => "Jupyter-style In [n] / Out [n] bordered computation cells",
            Self::Zen => "Ultra-minimal distraction-free focus, hairline quote bars, zero chrome",
        }
    }

    /// Applies the curated visual layout preset bundle for this style.
    /// Every arm sets the exact same layout field set and keeps `agent_fold_work`
    /// and user telemetry preferences orthogonal so preset switching never clobbers them.
    pub fn apply_preset_to(self, settings: &mut AppSettings) {
        settings.agent_chat_style = self;
        match self {
            Self::Reader => {
                settings.agent_font_style = AgentFontStyle::Sans;
                settings.agent_transcript_width = AgentTranscriptWidth::Wide;
                settings.agent_density = AgentDensity::Comfortable;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::RightPill;
                settings.agent_tool_visual_style = AgentToolVisualStyle::RichInline;
                settings.agent_thinking_style = AgentThinkingStyle::Timeline;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::FloatingCard;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::InlineComposer;
                settings.agent_show_heading_hashes = false;
            }
            Self::Spine => {
                settings.agent_font_style = AgentFontStyle::Auto;
                settings.agent_transcript_width = AgentTranscriptWidth::Balanced;
                settings.agent_density = AgentDensity::Comfortable;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::EditorialLeft;
                settings.agent_tool_visual_style = AgentToolVisualStyle::RichInline;
                settings.agent_thinking_style = AgentThinkingStyle::CompactRow;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::FloatingCard;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::InlineComposer;
                settings.agent_show_heading_hashes = false;
            }
            Self::Console => {
                settings.agent_font_style = AgentFontStyle::Mono;
                settings.agent_transcript_width = AgentTranscriptWidth::Full;
                settings.agent_density = AgentDensity::Compact;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::ConsoleRule;
                settings.agent_tool_visual_style = AgentToolVisualStyle::RichInline;
                settings.agent_thinking_style = AgentThinkingStyle::Timeline;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::DockedFlat;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::DockedFooter;
                settings.agent_show_heading_hashes = true;
            }
            Self::Messenger => {
                settings.agent_font_style = AgentFontStyle::Sans;
                settings.agent_transcript_width = AgentTranscriptWidth::Balanced;
                settings.agent_density = AgentDensity::Comfortable;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::RightPill;
                settings.agent_tool_visual_style = AgentToolVisualStyle::FramedCards;
                settings.agent_thinking_style = AgentThinkingStyle::CompactRow;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::CompactPills;
                settings.agent_context_bar_style = AgentContextBarStyle::RingChip;
                settings.agent_composer_shape = AgentComposerShape::ChatBubble;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::InlineComposer;
                settings.agent_show_heading_hashes = false;
            }
            Self::Studio => {
                settings.agent_font_style = AgentFontStyle::Sans;
                settings.agent_transcript_width = AgentTranscriptWidth::Wide;
                settings.agent_density = AgentDensity::Comfortable;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::RightPill;
                settings.agent_tool_visual_style = AgentToolVisualStyle::FramedCards;
                settings.agent_thinking_style = AgentThinkingStyle::Timeline;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::FloatingCard;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::InlineComposer;
                settings.agent_show_heading_hashes = false;
            }
            Self::SplitColumn => {
                settings.agent_font_style = AgentFontStyle::Auto;
                settings.agent_transcript_width = AgentTranscriptWidth::Wide;
                settings.agent_density = AgentDensity::Comfortable;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::MinimalText;
                settings.agent_tool_visual_style = AgentToolVisualStyle::RichInline;
                settings.agent_thinking_style = AgentThinkingStyle::Timeline;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::FloatingCard;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::InlineComposer;
                settings.agent_show_heading_hashes = false;
            }
            Self::Notebook => {
                settings.agent_font_style = AgentFontStyle::Mono;
                settings.agent_transcript_width = AgentTranscriptWidth::Wide;
                settings.agent_density = AgentDensity::Compact;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::MinimalText;
                settings.agent_tool_visual_style = AgentToolVisualStyle::FramedCards;
                settings.agent_thinking_style = AgentThinkingStyle::Narrative;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::TapeStrip;
                settings.agent_context_bar_style = AgentContextBarStyle::ProgressBar;
                settings.agent_composer_shape = AgentComposerShape::DockedFlat;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::DockedFooter;
                settings.agent_show_heading_hashes = false;
            }
            Self::Zen => {
                settings.agent_font_style = AgentFontStyle::Sans;
                settings.agent_transcript_width = AgentTranscriptWidth::Focused;
                settings.agent_density = AgentDensity::Spacious;
                settings.agent_user_bubble_style = AgentUserBubbleStyle::MinimalText;
                settings.agent_tool_visual_style = AgentToolVisualStyle::Minimal;
                settings.agent_thinking_style = AgentThinkingStyle::CompactRow;
                settings.agent_subagent_dock_style = AgentSubagentDockStyle::CompactPills;
                settings.agent_context_bar_style = AgentContextBarStyle::RingChip;
                settings.agent_composer_shape = AgentComposerShape::ChatBubble;
                settings.agent_composer_layout = AgentComposerLayout::Standard;
                settings.agent_status_bar_style = AgentStatusBarStyle::Minimal;
                settings.agent_show_heading_hashes = false;
            }
        }
    }
}

/// Tool approval policy for Agent sessions in the chat pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentPermissionMode {
    /// Ask before commands and file changes.
    Supervised,
    /// Auto-approve edits, ask before other actions.
    AutoAcceptEdits,
    /// Supported providers approve routine actions; others still ask.
    Auto,
    /// Allows commands and edits without prompts.
    #[default]
    FullAccess,
}

impl AgentPermissionMode {
    pub const ALL: &[Self] = &[
        Self::Supervised,
        Self::AutoAcceptEdits,
        Self::Auto,
        Self::FullAccess,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Supervised => "Supervised",
            Self::AutoAcceptEdits => "Auto-accept edits",
            Self::Auto => "Auto",
            Self::FullAccess => "Full access",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Supervised => "Ask before commands and file changes.",
            Self::AutoAcceptEdits => "Auto-approve edits, ask before other actions.",
            Self::Auto => "Supported providers approve routine actions; others still ask.",
            Self::FullAccess => "Allows commands and edits without prompts.",
        }
    }

    pub fn wire_str(self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::AutoAcceptEdits => "auto_accept_edits",
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }

    /// Maps to OMP's `--approval-mode` session flag (`always-ask|always-ask-cached|write|yolo`).
    pub fn omp_approval_mode(self) -> &'static str {
        match self {
            Self::Supervised => "always-ask",
            Self::AutoAcceptEdits => "write",
            Self::Auto => "write",
            Self::FullAccess => "yolo",
        }
    }
}

/// Filesystem sandboxing mode enforced around Agent sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentSandboxMode {
    /// The agent runs with the user's normal OS permissions.
    Off,
    /// Writes stay in this project, its worktree, and temp folders.
    #[default]
    WorkspaceWrite,
    /// Nothing is written except temp folders and explicitly allowed folders.
    ReadOnly,
}

impl AgentSandboxMode {
    pub const ALL: &[Self] = &[Self::Off, Self::WorkspaceWrite, Self::ReadOnly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WorkspaceWrite => "Workspace write",
            Self::ReadOnly => "Read-only",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Off => "The agent runs with your permissions",
            Self::WorkspaceWrite => "Writes stay in this project, its worktree and temp folders",
            Self::ReadOnly => "Nothing is written except temp folders and folders you allow",
        }
    }

    pub fn wire_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::WorkspaceWrite => "workspace_write",
            Self::ReadOnly => "read_only",
        }
    }
}

/// Preferred workspace isolation backend for Agent sessions (Ephemeral AI Lab LayerFS / Sandbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentIsolationMode {
    /// Automatically initializes & mounts LayerFS and starts Ephemeral Sandbox gateway when installed.
    Auto,
    /// Work directly in the current workspace folder without isolation.
    #[default]
    DirectCheckout,
    /// Fork & mount an isolated zero-copy LayerFS host workspace per agent session.
    LayerFsHost,
    /// Run isolated sessions via Ephemeral Sandbox gateway & MCP.
    EphemeralSandbox,
}

impl AgentIsolationMode {
    pub const ALL: &[Self] = &[
        Self::Auto,
        Self::DirectCheckout,
        Self::LayerFsHost,
        Self::EphemeralSandbox,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::DirectCheckout => "Direct",
            Self::LayerFsHost => "LayerFS",
            Self::EphemeralSandbox => "Sandbox",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::DirectCheckout => "Direct",
            Self::LayerFsHost => "LayerFS",
            Self::EphemeralSandbox => "Sandbox",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "Automatically run LayerFS host workspaces & Ephemeral Sandbox gateway whenever installed."
            }
            Self::DirectCheckout => "Run OMP directly in the current checkout directory.",
            Self::LayerFsHost => {
                "Fork & mount an isolated zero-copy LayerFS host workspace per session."
            }
            Self::EphemeralSandbox => {
                "Auto-start Ephemeral Sandbox gateway & attach sandbox tools over MCP."
            }
        }
    }
}

fn default_layerfs_store() -> String {
    "termemu".to_string()
}

/// User-defined MCP server entry persisted in `settings.json` and passed to ACP `session/new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomMcpServer {
    pub name: String,
    /// `"stdio"`, `"http"`, or `"sse"`.
    #[serde(default = "default_mcp_transport")]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_mcp_transport() -> String {
    "stdio".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptPreset {
    P10kConfig,
    Tern,
    Lean,
    #[default]
    Classic,
    Rainbow,
    Pure,
    Starship,
    Spaceship,
    RobbyRussell,
    Agnoster,
    CatppuccinPowerline,
    GruvboxRainbow,
    PastelPowerline,
    TokyoNight,
}

impl PromptPreset {
    pub const ALL: &[Self] = &[
        Self::P10kConfig,
        Self::Tern,
        Self::Lean,
        Self::Classic,
        Self::Rainbow,
        Self::Pure,
        Self::Starship,
        Self::Spaceship,
        Self::RobbyRussell,
        Self::Agnoster,
        Self::CatppuccinPowerline,
        Self::GruvboxRainbow,
        Self::PastelPowerline,
        Self::TokyoNight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::P10kConfig => "p10k",
            Self::Tern => "Tern",
            Self::Lean => "Lean",
            Self::Classic => "Classic",
            Self::Rainbow => "Rainbow",
            Self::Pure => "Pure",
            Self::Starship => "Starship",
            Self::Spaceship => "Spaceship",
            Self::RobbyRussell => "Robby Russell",
            Self::Agnoster => "Agnoster",
            Self::CatppuccinPowerline => "Catppuccin",
            Self::GruvboxRainbow => "Gruvbox",
            Self::PastelPowerline => "Pastel",
            Self::TokyoNight => "Tokyo Night",
        }
    }

    pub fn defaults(self) -> PromptStyleSpec {
        match self {
            Self::P10kConfig => PromptStyleSpec {
                colors: PromptColorScheme::Classic,
                fill: PromptFill::Blocks,
                shape: PromptShape::Arrow,
                frame: PromptFrame::Rounded,
                separators: PromptSeparator::Dot,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::FullPath,
                icons: true,
                clock_style: PromptClockStyle::Hour24WithSeconds,
            },
            Self::Tern => PromptStyleSpec {
                colors: PromptColorScheme::Tern,
                fill: PromptFill::Blocks,
                shape: PromptShape::Pill,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::FromRepo,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::Lean => PromptStyleSpec {
                colors: PromptColorScheme::Lean,
                fill: PromptFill::Text,
                shape: PromptShape::Square,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Compact,
                directory_style: PromptDirectoryStyle::FromRepo,
                icons: false,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::Classic => PromptStyleSpec {
                colors: PromptColorScheme::Classic,
                fill: PromptFill::Text,
                shape: PromptShape::Arrow,
                frame: PromptFrame::None,
                separators: PromptSeparator::Dot,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::FullPath,
                icons: true,
                clock_style: PromptClockStyle::Hour24WithSeconds,
            },
            Self::Rainbow => PromptStyleSpec {
                colors: PromptColorScheme::Rainbow,
                fill: PromptFill::Blocks,
                shape: PromptShape::Arrow,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::FullPath,
                icons: true,
                clock_style: PromptClockStyle::Hour24WithSeconds,
            },
            Self::Pure => PromptStyleSpec {
                colors: PromptColorScheme::Pure,
                fill: PromptFill::Text,
                shape: PromptShape::Square,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::BranchOnly,
                directory_style: PromptDirectoryStyle::FromRepo,
                icons: false,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::Starship => PromptStyleSpec {
                colors: PromptColorScheme::Starship,
                fill: PromptFill::Text,
                shape: PromptShape::Rounded,
                frame: PromptFrame::None,
                separators: PromptSeparator::Words,
                git_style: PromptGitStyle::Symbols,
                directory_style: PromptDirectoryStyle::LastThree,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::Spaceship => PromptStyleSpec {
                colors: PromptColorScheme::Starship,
                fill: PromptFill::Text,
                shape: PromptShape::Rounded,
                frame: PromptFrame::None,
                separators: PromptSeparator::Words,
                git_style: PromptGitStyle::Symbols,
                directory_style: PromptDirectoryStyle::LastThree,
                icons: true,
                clock_style: PromptClockStyle::Hour24WithSeconds,
            },
            Self::RobbyRussell => PromptStyleSpec {
                colors: PromptColorScheme::Classic,
                fill: PromptFill::Text,
                shape: PromptShape::Square,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::GitParen,
                directory_style: PromptDirectoryStyle::LastOnly,
                icons: false,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::Agnoster => PromptStyleSpec {
                colors: PromptColorScheme::Agnoster,
                fill: PromptFill::Blocks,
                shape: PromptShape::Arrow,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Symbols,
                directory_style: PromptDirectoryStyle::FullPath,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::CatppuccinPowerline => PromptStyleSpec {
                colors: PromptColorScheme::Catppuccin,
                fill: PromptFill::Blocks,
                shape: PromptShape::Rounded,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::LastThree,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::GruvboxRainbow => PromptStyleSpec {
                colors: PromptColorScheme::Gruvbox,
                fill: PromptFill::Blocks,
                shape: PromptShape::Slanted,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::LastThree,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
            Self::PastelPowerline => PromptStyleSpec {
                colors: PromptColorScheme::Pastel,
                fill: PromptFill::Blocks,
                shape: PromptShape::Pill,
                frame: PromptFrame::None,
                separators: PromptSeparator::Space,
                git_style: PromptGitStyle::Compact,
                directory_style: PromptDirectoryStyle::FromRepo,
                icons: true,
                clock_style: PromptClockStyle::Hour12,
            },
            Self::TokyoNight => PromptStyleSpec {
                colors: PromptColorScheme::TokyoNight,
                fill: PromptFill::Blocks,
                shape: PromptShape::Chips,
                frame: PromptFrame::Rounded,
                separators: PromptSeparator::Bar,
                git_style: PromptGitStyle::Counts,
                directory_style: PromptDirectoryStyle::FromRepo,
                icons: true,
                clock_style: PromptClockStyle::Hour24,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptColorScheme {
    Tern,
    #[default]
    Classic,
    Rainbow,
    Lean,
    Pure,
    Starship,
    Agnoster,
    Catppuccin,
    Gruvbox,
    Pastel,
    TokyoNight,
    Nord,
    Dracula,
    Monochrome,
}

impl PromptColorScheme {
    pub const ALL: &[Self] = &[
        Self::Tern,
        Self::Classic,
        Self::Rainbow,
        Self::Lean,
        Self::Pure,
        Self::Starship,
        Self::Agnoster,
        Self::Catppuccin,
        Self::Gruvbox,
        Self::Pastel,
        Self::TokyoNight,
        Self::Nord,
        Self::Dracula,
        Self::Monochrome,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tern => "Tern",
            Self::Classic => "Classic",
            Self::Rainbow => "Rainbow",
            Self::Lean => "Lean",
            Self::Pure => "Pure",
            Self::Starship => "Starship",
            Self::Agnoster => "Agnoster",
            Self::Catppuccin => "Catppuccin",
            Self::Gruvbox => "Gruvbox",
            Self::Pastel => "Pastel",
            Self::TokyoNight => "Tokyo Night",
            Self::Nord => "Nord",
            Self::Dracula => "Dracula",
            Self::Monochrome => "Mono",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptFill {
    Blocks,
    #[default]
    Text,
}

impl PromptFill {
    pub const ALL: &[Self] = &[Self::Blocks, Self::Text];

    pub fn label(self) -> &'static str {
        match self {
            Self::Blocks => "Blocks",
            Self::Text => "Text",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptShape {
    Rounded,
    Pill,
    #[default]
    Arrow,
    Slanted,
    Square,
    Chips,
    Fade,
}

impl PromptShape {
    pub const ALL: &[Self] = &[
        Self::Rounded,
        Self::Pill,
        Self::Arrow,
        Self::Slanted,
        Self::Square,
        Self::Chips,
        Self::Fade,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rounded => "Rounded",
            Self::Pill => "Pill",
            Self::Arrow => "Arrow",
            Self::Slanted => "Slanted",
            Self::Square => "Square",
            Self::Chips => "Chips",
            Self::Fade => "Fade",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptFrame {
    #[default]
    None,
    Rounded,
    Square,
}

impl PromptFrame {
    pub const ALL: &[Self] = &[Self::None, Self::Rounded, Self::Square];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Rounded => "Rounded",
            Self::Square => "Square",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptSeparator {
    Space,
    Words,
    #[default]
    Dot,
    Bar,
}

impl PromptSeparator {
    pub const ALL: &[Self] = &[Self::Space, Self::Words, Self::Dot, Self::Bar];

    pub fn label(self) -> &'static str {
        match self {
            Self::Space => "Space",
            Self::Words => "Words",
            Self::Dot => "Dot",
            Self::Bar => "Bar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptGitStyle {
    #[default]
    Counts,
    Symbols,
    Compact,
    BranchOnly,
    GitParen,
}

impl PromptGitStyle {
    pub const ALL: &[Self] = &[
        Self::Counts,
        Self::Symbols,
        Self::Compact,
        Self::BranchOnly,
        Self::GitParen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Counts => "Counts",
            Self::Symbols => "Symbols",
            Self::Compact => "Compact",
            Self::BranchOnly => "Branch",
            Self::GitParen => "git:(main)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptDirectoryStyle {
    #[default]
    FullPath,
    FromRepo,
    LastThree,
    LastOnly,
}

impl PromptDirectoryStyle {
    pub const ALL: &[Self] = &[
        Self::FullPath,
        Self::FromRepo,
        Self::LastThree,
        Self::LastOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FullPath => "Full path",
            Self::FromRepo => "From repo",
            Self::LastThree => "Last 3",
            Self::LastOnly => "Folder",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptClockStyle {
    Hour24,
    #[default]
    Hour24WithSeconds,
    Hour12,
}

impl PromptClockStyle {
    pub const ALL: &[Self] = &[Self::Hour24, Self::Hour24WithSeconds, Self::Hour12];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hour24 => "24h",
            Self::Hour24WithSeconds => "24h:ss",
            Self::Hour12 => "12h",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptSegment {
    OsIcon,
    Directory,
    Git,
    CommandDuration,
    NodeVersion,
    RustVersion,
    PythonVenv,
    Context,
    ExitStatus,
    Clock,
    Host,
    Shell,
}

impl PromptSegment {
    pub const ALL: &[Self] = &[
        Self::OsIcon,
        Self::Directory,
        Self::Git,
        Self::CommandDuration,
        Self::NodeVersion,
        Self::RustVersion,
        Self::PythonVenv,
        Self::Context,
        Self::ExitStatus,
        Self::Clock,
        Self::Host,
        Self::Shell,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OsIcon => "OS icon",
            Self::Directory => "Directory",
            Self::Git => "Git",
            Self::CommandDuration => "Duration",
            Self::NodeVersion => "Node",
            Self::RustVersion => "Rust",
            Self::PythonVenv => "Python",
            Self::Context => "Context",
            Self::ExitStatus => "Exit",
            Self::Clock => "Clock",
            Self::Host => "Host",
            Self::Shell => "Shell",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptStyleSpec {
    pub colors: PromptColorScheme,
    pub fill: PromptFill,
    pub shape: PromptShape,
    pub frame: PromptFrame,
    pub separators: PromptSeparator,
    pub git_style: PromptGitStyle,
    pub directory_style: PromptDirectoryStyle,
    pub icons: bool,
    pub clock_style: PromptClockStyle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalPromptSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub preset: PromptPreset,
    #[serde(default)]
    pub colors: PromptColorScheme,
    #[serde(default)]
    pub fill: PromptFill,
    #[serde(default)]
    pub shape: PromptShape,
    #[serde(default)]
    pub frame: PromptFrame,
    #[serde(default)]
    pub separators: PromptSeparator,
    #[serde(default)]
    pub git_style: PromptGitStyle,
    #[serde(default)]
    pub directory_style: PromptDirectoryStyle,
    #[serde(default = "default_true")]
    pub icons: bool,
    #[serde(default)]
    pub clock_style: PromptClockStyle,
    #[serde(default = "default_true")]
    pub blank_line: bool,
    #[serde(default)]
    pub custom_prompt_glyph: String,
    #[serde(default = "default_prompt_left_segments")]
    pub left_segments: Vec<PromptSegment>,
    #[serde(default = "default_prompt_right_segments")]
    pub right_segments: Vec<PromptSegment>,
}

impl Default for TerminalPromptSettings {
    fn default() -> Self {
        let preset = PromptPreset::Classic;
        let spec = preset.defaults();
        Self {
            enabled: true,
            preset,
            colors: spec.colors,
            fill: spec.fill,
            shape: spec.shape,
            frame: spec.frame,
            separators: spec.separators,
            git_style: spec.git_style,
            directory_style: spec.directory_style,
            icons: spec.icons,
            clock_style: spec.clock_style,
            blank_line: true,
            custom_prompt_glyph: String::new(),
            left_segments: default_prompt_left_segments(),
            right_segments: default_prompt_right_segments(),
        }
    }
}

impl TerminalPromptSettings {
    pub fn apply_preset(&mut self, preset: PromptPreset) {
        let spec = preset.defaults();
        self.preset = preset;
        self.colors = spec.colors;
        self.fill = spec.fill;
        self.shape = spec.shape;
        self.frame = spec.frame;
        self.separators = spec.separators;
        self.git_style = spec.git_style;
        self.directory_style = spec.directory_style;
        self.icons = spec.icons;
        self.clock_style = spec.clock_style;
    }

    pub fn toggle_segment(&mut self, segment: PromptSegment, on_right: bool) {
        let in_left = self.left_segments.contains(&segment);
        let in_right = self.right_segments.contains(&segment);
        if in_left || in_right {
            self.left_segments.retain(|&s| s != segment);
            self.right_segments.retain(|&s| s != segment);
        } else if on_right {
            self.right_segments.push(segment);
        } else {
            self.left_segments.push(segment);
        }
    }

    pub fn sanitize(&mut self) {
        self.custom_prompt_glyph = self
            .custom_prompt_glyph
            .trim()
            .chars()
            .take(8)
            .collect();
        let mut seen = HashSet::new();
        self.left_segments.retain(|seg| seen.insert(*seg));
        self.right_segments.retain(|seg| seen.insert(*seg));
    }
}

/// Configuration for the Agent & Terminal notification center, toasts, sounds, and macOS banners.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub do_not_disturb: bool,
    #[serde(default = "default_true")]
    pub in_app_toasts: bool,
    #[serde(default = "default_true")]
    pub sticky_needs_input: bool,
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    #[serde(default)]
    pub desktop_when_focused: bool,
    #[serde(default = "default_sound")]
    pub sound: String,
    #[serde(default = "default_true")]
    pub suppress_focused_pane: bool,
    #[serde(default = "default_true")]
    pub promote_agent_bell: bool,
    #[serde(default = "default_true")]
    pub notify_on_background_exit: bool,
}

fn default_sound() -> String {
    "Glass".to_string()
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            do_not_disturb: false,
            in_app_toasts: true,
            sticky_needs_input: true,
            desktop_notifications: true,
            desktop_when_focused: false,
            sound: default_sound(),
            suppress_focused_pane: true,
            promote_agent_bell: true,
            notify_on_background_exit: true,
        }
    }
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
            (clamp_finite(v, fallback, min, max) * 100.0).round() / 100.0
        };
        self.brightness = fix(self.brightness, -0.35, 0.35, 0.0);
        self.contrast = fix(self.contrast, -0.35, 0.35, 0.0);
        self.gamma = fix(self.gamma, 0.70, 1.40, 1.0);
        self.saturation = fix(self.saturation, -1.0, 0.60, 0.0);
        self.vibrance = fix(self.vibrance, -0.50, 0.50, 0.0);
        self.warmth = fix(self.warmth, -0.35, 0.35, 0.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    // Layout & Interface Style
    pub layout: LayoutMode,
    #[serde(default)]
    pub rail_side: RailSide,
    #[serde(default = "default_rail_width")]
    pub rail_width: f32,
    #[serde(default)]
    pub rail_collapsed: bool,
    pub window_material: WindowMaterial,
    pub appearance_mode: AppearanceMode,
    pub theme_id: String,
    #[serde(default = "default_theme_dark")]
    pub theme_dark: String,
    #[serde(default = "default_theme_light")]
    pub theme_light: String,
    #[serde(default)]
    pub follow_omp_theme: bool,
    #[serde(default)]
    pub accent_preset: AccentPreset,
    pub color_adjustments: ColorAdjustments,
    #[serde(default)]
    pub background_image: BackgroundImageSettings,
    #[serde(default = "default_chrome_contrast")]
    pub chrome_contrast: f32,
    pub window_opacity: f32,
    pub pane_opacity: f32,
    pub unfocused_pane_opacity: f32,
    pub pane_radius: f32,
    pub pane_padding: f32,
    #[serde(default = "default_pane_padding_y")]
    pub pane_padding_y: f32,
    pub pane_margin: f32,
    pub ui_density: UiDensity,
    pub app_zoom: f32,
    #[serde(default)]
    pub reduce_motion: bool,

    // Terminal Typography, Scrolling, Prompt & Behavior
    pub font_family: String,
    pub font_size: f32,
    pub line_height_multiplier: f32,
    #[serde(default = "default_true")]
    pub font_ligatures: bool,
    #[serde(default = "default_true")]
    pub bold_is_bright: bool,
    pub cursor_shape: CursorStyleSetting,
    pub cursor_blink: bool,
    #[serde(default = "default_true")]
    pub cursor_smooth_blink: bool,
    #[serde(default = "default_true")]
    pub cursor_glide: bool,
    #[serde(default)]
    pub cursor_programs_lock: bool,
    #[serde(default)]
    pub pointer_shape: PointerShape,
    pub scrollback_lines: usize,
    #[serde(default)]
    pub scrollbar_visibility: ScrollbarVisibility,
    #[serde(default = "default_scroll_speed_percent")]
    pub scroll_speed_percent: u16,
    #[serde(default = "default_true")]
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    #[serde(default = "default_true")]
    pub trim_trailing_whitespace: bool,
    #[serde(default = "default_semantic_escape_chars")]
    pub semantic_escape_chars: String,
    #[serde(default = "default_true")]
    pub confirm_multiline_paste: bool,
    #[serde(default = "default_true")]
    pub scroll_to_bottom_on_input: bool,
    pub bell_behavior: BellBehavior,
    pub close_on_exit: CloseOnExit,
    #[serde(default)]
    pub confirm_close_running: bool,
    pub default_shell: Option<String>,
    #[serde(default)]
    pub startup_directory: String,
    #[serde(default)]
    pub prompt: TerminalPromptSettings,

    // Files & Editor Side Panel
    pub show_hidden_files: bool,
    pub files_panel_width: f32,
    #[serde(default = "default_companion_panel_width")]
    pub companion_panel_width: f32,
    #[serde(default = "default_true")]
    pub viewer_line_numbers: bool,
    pub viewer_font_size: f32,
    #[serde(default = "default_editor_tab_size")]
    pub editor_tab_size: u8,
    #[serde(default = "default_true")]
    pub editor_insert_spaces: bool,
    #[serde(default)]
    pub editor_word_wrap: bool,
    #[serde(default)]
    pub editor_trim_trailing_whitespace: bool,
    #[serde(default = "default_true")]
    pub editor_insert_final_newline: bool,
    #[serde(default)]
    pub editor_keymap: EditorKeymap,
    #[serde(default)]
    pub files_auto_hide_on_open: bool,

    // OMP Agent (CLI vs ACP + MCP Frontend, Chat, Appearance & LayerFS/Ephemeral Sandbox Isolation)
    #[serde(default)]
    pub agent_interface_mode: AgentInterfaceMode,
    #[serde(default)]
    pub agent_open_placement: AgentOpenPlacement,
    #[serde(default)]
    pub agent_chat_style: AgentChatStyle,
    #[serde(default = "default_true")]
    pub agent_fold_work: bool,
    #[serde(default = "default_true")]
    pub agent_keep_composer_open: bool,
    #[serde(default)]
    pub agent_backdrop_style: AgentBackdropStyle,
    #[serde(default)]
    pub agent_hero_style: AgentHeroStyle,
    #[serde(default)]
    pub agent_transcript_width: AgentTranscriptWidth,
    #[serde(default)]
    pub agent_density: AgentDensity,
    #[serde(default)]
    pub agent_font_style: AgentFontStyle,
    #[serde(default = "default_agent_font_size")]
    pub agent_font_size: f32,
    #[serde(default)]
    pub agent_user_bubble_style: AgentUserBubbleStyle,
    #[serde(default)]
    pub agent_thinking_style: AgentThinkingStyle,
    #[serde(default)]
    pub agent_composer_shape: AgentComposerShape,
    #[serde(default)]
    pub agent_composer_layout: AgentComposerLayout,
    #[serde(default)]
    pub agent_tool_visual_style: AgentToolVisualStyle,
    #[serde(default)]
    pub agent_diff_style: AgentDiffViewStyle,
    #[serde(default)]
    pub agent_subagent_dock_style: AgentSubagentDockStyle,
    #[serde(default)]
    pub agent_context_bar_style: AgentContextBarStyle,
    #[serde(default)]
    pub agent_status_bar_style: AgentStatusBarStyle,
    #[serde(default = "default_true")]
    pub agent_show_prompt_rail: bool,
    #[serde(default = "default_true")]
    pub agent_show_token_counts: bool,
    #[serde(default = "default_true")]
    pub agent_show_session_cost: bool,
    #[serde(default = "default_true")]
    pub agent_show_activity_ticker: bool,
    #[serde(default = "default_true")]
    pub agent_show_tool_timings: bool,
    #[serde(default)]
    pub agent_show_heading_hashes: bool,
    #[serde(default)]
    pub agent_permission_mode: AgentPermissionMode,
    #[serde(default)]
    pub agent_sandbox_mode: AgentSandboxMode,
    #[serde(default = "default_true")]
    pub agent_sandbox_network_access: bool,
    #[serde(default)]
    pub agent_sandbox_allowed_dirs: Vec<String>,
    #[serde(default)]
    pub agent_sandbox_allowed_hosts: Vec<String>,
    #[serde(default)]
    pub agent_isolation_mode: AgentIsolationMode,
    #[serde(default = "default_layerfs_store")]
    pub agent_layerfs_store: String,
    #[serde(default)]
    pub agent_attach_layerfs_mcp: bool,
    #[serde(default)]
    pub agent_layerfs_mcp_admin: bool,
    #[serde(default)]
    pub agent_attach_sandbox_mgmt_mcp: bool,
    #[serde(default)]
    pub agent_attach_sandbox_runtime_mcp: bool,
    #[serde(default)]
    pub agent_attach_sandbox_obs_mcp: bool,
    #[serde(default)]
    pub agent_default_kind: crate::agent::AgentKind,
    #[serde(default)]
    pub agent_emu_binary: Option<String>,
    #[serde(default)]
    pub agent_omp_binary: Option<String>,
    #[serde(default)]
    pub agent_claude_binary: Option<String>,
    #[serde(default)]
    pub agent_antigravity_binary: Option<String>,
    #[serde(default)]
    pub agent_codex_binary: Option<String>,
    #[serde(default)]
    pub agent_pi_binary: Option<String>,
    #[serde(default)]
    pub agent_custom_mcp_servers: Vec<CustomMcpServer>,
    #[serde(default)]
    pub agent_enabled_mcp_servers: Vec<String>,
    #[serde(default)]
    pub agent_disabled_mcp_servers: Vec<String>,

    // Sessions, Daemon, Menu Bar, Updates & Custom Keyboard Shortcuts
    #[serde(default = "default_true")]
    pub restore_session_on_launch: bool,
    #[serde(default = "default_true")]
    pub auto_start_daemon: bool,
    #[serde(default = "default_true")]
    pub show_menubar_icon: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub keybinding_overrides: HashMap<String, String>,

    // Agent & Terminal Notifications
    #[serde(default)]
    pub notifications: NotificationSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            layout: LayoutMode::Rail,
            rail_side: RailSide::Left,
            rail_width: DEFAULT_RAIL_WIDTH,
            rail_collapsed: false,
            window_material: WindowMaterial::LiquidGlass,
            appearance_mode: AppearanceMode::Dark,
            theme_id: default_theme_dark(),
            theme_dark: default_theme_dark(),
            theme_light: default_theme_light(),
            follow_omp_theme: false,
            accent_preset: AccentPreset::ThemeDefault,
            color_adjustments: ColorAdjustments::default(),
            background_image: BackgroundImageSettings::default(),
            chrome_contrast: DEFAULT_CHROME_CONTRAST,
            window_opacity: 0.80,
            pane_opacity: 0.88,
            unfocused_pane_opacity: 0.92,
            pane_radius: 0.0,
            pane_padding: 12.0,
            pane_padding_y: 12.0,
            pane_margin: 0.0,
            ui_density: UiDensity::Comfortable,
            app_zoom: DEFAULT_APP_ZOOM,
            reduce_motion: false,
            font_family: "Geist Mono".to_string(),
            font_size: 13.0,
            line_height_multiplier: 1.28,
            font_ligatures: true,
            bold_is_bright: true,
            cursor_shape: CursorStyleSetting::Block,
            cursor_blink: false,
            cursor_smooth_blink: true,
            cursor_glide: true,
            cursor_programs_lock: false,
            pointer_shape: PointerShape::IBeam,
            scrollback_lines: 10_000,
            scrollbar_visibility: ScrollbarVisibility::Automatic,
            scroll_speed_percent: 100,
            option_as_meta: true,
            copy_on_select: false,
            trim_trailing_whitespace: true,
            semantic_escape_chars: DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string(),
            confirm_multiline_paste: true,
            scroll_to_bottom_on_input: true,
            bell_behavior: BellBehavior::VisualFlash,
            close_on_exit: CloseOnExit::CloseIfClean,
            confirm_close_running: false,
            default_shell: None,
            startup_directory: String::new(),
            prompt: TerminalPromptSettings::default(),
            show_hidden_files: false,
            files_panel_width: 224.0,
            companion_panel_width: default_companion_panel_width(),
            viewer_line_numbers: true,
            viewer_font_size: 12.0,
            editor_tab_size: 4,
            editor_insert_spaces: true,
            editor_word_wrap: false,
            editor_trim_trailing_whitespace: false,
            editor_insert_final_newline: true,
            editor_keymap: EditorKeymap::Direct,
            files_auto_hide_on_open: false,
            agent_interface_mode: AgentInterfaceMode::AcpFrontend,
            agent_open_placement: AgentOpenPlacement::Replace,
            agent_chat_style: AgentChatStyle::Reader,
            agent_fold_work: true,
            agent_keep_composer_open: true,
            agent_backdrop_style: AgentBackdropStyle::ThemeMatch,
            agent_hero_style: AgentHeroStyle::DotMatrixCards,
            agent_transcript_width: AgentTranscriptWidth::Wide,
            agent_density: AgentDensity::Comfortable,
            agent_font_style: AgentFontStyle::Sans,
            agent_font_size: default_agent_font_size(),
            agent_user_bubble_style: AgentUserBubbleStyle::RightPill,
            agent_thinking_style: AgentThinkingStyle::Timeline,
            agent_composer_shape: AgentComposerShape::FloatingCard,
            agent_composer_layout: AgentComposerLayout::Standard,
            agent_tool_visual_style: AgentToolVisualStyle::RichInline,
            agent_diff_style: AgentDiffViewStyle::Unified,
            agent_subagent_dock_style: AgentSubagentDockStyle::TapeStrip,
            agent_context_bar_style: AgentContextBarStyle::ProgressBar,
            agent_status_bar_style: AgentStatusBarStyle::InlineComposer,
            agent_show_prompt_rail: true,
            agent_show_token_counts: true,
            agent_show_session_cost: true,
            agent_show_activity_ticker: true,
            agent_show_tool_timings: true,
            agent_show_heading_hashes: false,
            agent_permission_mode: AgentPermissionMode::FullAccess,
            agent_sandbox_mode: AgentSandboxMode::WorkspaceWrite,
            agent_sandbox_network_access: true,
            agent_sandbox_allowed_dirs: Vec::new(),
            agent_sandbox_allowed_hosts: Vec::new(),
            agent_isolation_mode: AgentIsolationMode::DirectCheckout,
            agent_layerfs_store: default_layerfs_store(),
            agent_attach_layerfs_mcp: false,
            agent_layerfs_mcp_admin: false,
            agent_attach_sandbox_mgmt_mcp: false,
            agent_attach_sandbox_runtime_mcp: false,
            agent_attach_sandbox_obs_mcp: false,
            agent_default_kind: crate::agent::AgentKind::Emu,
            agent_emu_binary: None,
            agent_omp_binary: None,
            agent_claude_binary: None,
            agent_antigravity_binary: None,
            agent_codex_binary: None,
            agent_pi_binary: None,
            agent_custom_mcp_servers: Vec::new(),
            agent_enabled_mcp_servers: Vec::new(),
            agent_disabled_mcp_servers: Vec::new(),
            restore_session_on_launch: true,
            auto_start_daemon: true,
            show_menubar_icon: true,
            auto_check_updates: true,
            keybinding_overrides: HashMap::new(),
            notifications: NotificationSettings::default(),
        }
    }
}

impl AppSettings {
    /// Returns the paired dark or light theme id for the resolved appearance mode.
    pub fn active_theme_id(&self, os_is_dark: bool) -> &str {
        if self.appearance_mode.is_dark(os_is_dark) {
            &self.theme_dark
        } else {
            &self.theme_light
        }
    }

    /// Drift-proof check for whether any visual/theme/layout/material/opacity/gap/radius/
    /// padding/density/zoom/font/cursor/pointer/background/rail/color-adjustment/agent-visual/
    /// prompt-visual field changed relative to `prev`.
    ///
    /// Exhaustively destructures `AppSettings` so adding a new field requires explicitly
    /// classifying it as visual or non-visual.
    pub fn visual_fingerprint_changed(&self, prev: &Self) -> bool {
        let Self {
            layout,
            rail_side,
            rail_width,
            rail_collapsed,
            window_material,
            appearance_mode,
            theme_id,
            theme_dark,
            theme_light,
            follow_omp_theme,
            accent_preset,
            color_adjustments,
            background_image,
            chrome_contrast,
            window_opacity,
            pane_opacity,
            unfocused_pane_opacity,
            pane_radius,
            pane_padding,
            pane_padding_y,
            pane_margin,
            ui_density,
            app_zoom,
            reduce_motion,
            font_family,
            font_size,
            line_height_multiplier,
            font_ligatures,
            bold_is_bright,
            cursor_shape,
            cursor_blink,
            cursor_smooth_blink,
            cursor_glide,
            cursor_programs_lock,
            pointer_shape,
            scrollbar_visibility,
            prompt,
            show_hidden_files,
            files_panel_width,
            companion_panel_width,
            viewer_line_numbers,
            viewer_font_size,
            editor_word_wrap,
            agent_chat_style,
            agent_fold_work,
            agent_keep_composer_open,
            agent_backdrop_style,
            agent_hero_style,
            agent_transcript_width,
            agent_density,
            agent_font_style,
            agent_font_size,
            agent_user_bubble_style,
            agent_thinking_style,
            agent_composer_shape,
            agent_composer_layout,
            agent_tool_visual_style,
            agent_diff_style,
            agent_subagent_dock_style,
            agent_context_bar_style,
            agent_status_bar_style,
            agent_show_prompt_rail,
            agent_show_token_counts,
            agent_show_session_cost,
            agent_show_activity_ticker,
            agent_show_tool_timings,
            agent_show_heading_hashes,
            // Non-visual behavior/backend/persistence fields:
            scrollback_lines: _,
            scroll_speed_percent: _,
            option_as_meta: _,
            copy_on_select: _,
            trim_trailing_whitespace: _,
            semantic_escape_chars: _,
            confirm_multiline_paste: _,
            scroll_to_bottom_on_input: _,
            bell_behavior: _,
            close_on_exit: _,
            confirm_close_running: _,
            default_shell: _,
            startup_directory: _,
            editor_tab_size: _,
            editor_insert_spaces: _,
            editor_trim_trailing_whitespace: _,
            editor_insert_final_newline: _,
            editor_keymap: _,
            files_auto_hide_on_open: _,
            agent_interface_mode: _,
            agent_open_placement: _,
            agent_permission_mode: _,
            agent_sandbox_mode: _,
            agent_sandbox_network_access: _,
            agent_sandbox_allowed_dirs: _,
            agent_sandbox_allowed_hosts: _,
            agent_isolation_mode: _,
            agent_layerfs_store: _,
            agent_attach_layerfs_mcp: _,
            agent_layerfs_mcp_admin: _,
            agent_attach_sandbox_mgmt_mcp: _,
            agent_attach_sandbox_runtime_mcp: _,
            agent_attach_sandbox_obs_mcp: _,
            agent_default_kind: _,
            agent_emu_binary: _,
            agent_omp_binary: _,
            agent_claude_binary: _,
            agent_antigravity_binary: _,
            agent_codex_binary: _,
            agent_pi_binary: _,
            agent_custom_mcp_servers: _,
            agent_enabled_mcp_servers: _,
            agent_disabled_mcp_servers: _,
            restore_session_on_launch: _,
            auto_start_daemon: _,
            show_menubar_icon: _,
            auto_check_updates: _,
            keybinding_overrides: _,
            notifications: _,
        } = self;

        *layout != prev.layout
            || *rail_side != prev.rail_side
            || *rail_width != prev.rail_width
            || *rail_collapsed != prev.rail_collapsed
            || *window_material != prev.window_material
            || *appearance_mode != prev.appearance_mode
            || *theme_id != prev.theme_id
            || *theme_dark != prev.theme_dark
            || *theme_light != prev.theme_light
            || *follow_omp_theme != prev.follow_omp_theme
            || *accent_preset != prev.accent_preset
            || *color_adjustments != prev.color_adjustments
            || *background_image != prev.background_image
            || *chrome_contrast != prev.chrome_contrast
            || *window_opacity != prev.window_opacity
            || *pane_opacity != prev.pane_opacity
            || *unfocused_pane_opacity != prev.unfocused_pane_opacity
            || *pane_radius != prev.pane_radius
            || *pane_padding != prev.pane_padding
            || *pane_padding_y != prev.pane_padding_y
            || *pane_margin != prev.pane_margin
            || *ui_density != prev.ui_density
            || *app_zoom != prev.app_zoom
            || *reduce_motion != prev.reduce_motion
            || *font_family != prev.font_family
            || *font_size != prev.font_size
            || *line_height_multiplier != prev.line_height_multiplier
            || *font_ligatures != prev.font_ligatures
            || *bold_is_bright != prev.bold_is_bright
            || *cursor_shape != prev.cursor_shape
            || *cursor_blink != prev.cursor_blink
            || *cursor_smooth_blink != prev.cursor_smooth_blink
            || *cursor_glide != prev.cursor_glide
            || *cursor_programs_lock != prev.cursor_programs_lock
            || *pointer_shape != prev.pointer_shape
            || *scrollbar_visibility != prev.scrollbar_visibility
            || *prompt != prev.prompt
            || *show_hidden_files != prev.show_hidden_files
            || *files_panel_width != prev.files_panel_width
            || *companion_panel_width != prev.companion_panel_width
            || *viewer_line_numbers != prev.viewer_line_numbers
            || *viewer_font_size != prev.viewer_font_size
            || *editor_word_wrap != prev.editor_word_wrap
            || *agent_chat_style != prev.agent_chat_style
            || *agent_fold_work != prev.agent_fold_work
            || *agent_keep_composer_open != prev.agent_keep_composer_open
            || *agent_backdrop_style != prev.agent_backdrop_style
            || *agent_hero_style != prev.agent_hero_style
            || *agent_transcript_width != prev.agent_transcript_width
            || *agent_density != prev.agent_density
            || *agent_font_style != prev.agent_font_style
            || *agent_font_size != prev.agent_font_size
            || *agent_user_bubble_style != prev.agent_user_bubble_style
            || *agent_thinking_style != prev.agent_thinking_style
            || *agent_composer_shape != prev.agent_composer_shape
            || *agent_composer_layout != prev.agent_composer_layout
            || *agent_tool_visual_style != prev.agent_tool_visual_style
            || *agent_diff_style != prev.agent_diff_style
            || *agent_subagent_dock_style != prev.agent_subagent_dock_style
            || *agent_context_bar_style != prev.agent_context_bar_style
            || *agent_status_bar_style != prev.agent_status_bar_style
            || *agent_show_prompt_rail != prev.agent_show_prompt_rail
            || *agent_show_token_counts != prev.agent_show_token_counts
            || *agent_show_session_cost != prev.agent_show_session_cost
            || *agent_show_activity_ticker != prev.agent_show_activity_ticker
            || *agent_show_tool_timings != prev.agent_show_tool_timings
            || *agent_show_heading_hashes != prev.agent_show_heading_hashes
    }

    /// Resets only the Agent UI & appearance customization fields back to defaults
    /// while preserving terminal, provider, MCP, sandbox, and workspace settings.
    pub fn reset_agent_appearance_defaults(&mut self) {
        let d = Self::default();
        self.agent_chat_style = d.agent_chat_style;
        self.agent_fold_work = d.agent_fold_work;
        self.agent_keep_composer_open = d.agent_keep_composer_open;
        self.agent_backdrop_style = d.agent_backdrop_style;
        self.agent_hero_style = d.agent_hero_style;
        self.agent_transcript_width = d.agent_transcript_width;
        self.agent_density = d.agent_density;
        self.agent_font_style = d.agent_font_style;
        self.agent_font_size = d.agent_font_size;
        self.agent_user_bubble_style = d.agent_user_bubble_style;
        self.agent_thinking_style = d.agent_thinking_style;
        self.agent_composer_shape = d.agent_composer_shape;
        self.agent_composer_layout = d.agent_composer_layout;
        self.agent_tool_visual_style = d.agent_tool_visual_style;
        self.agent_diff_style = d.agent_diff_style;
        self.agent_subagent_dock_style = d.agent_subagent_dock_style;
        self.agent_context_bar_style = d.agent_context_bar_style;
        self.agent_status_bar_style = d.agent_status_bar_style;
        self.agent_show_prompt_rail = d.agent_show_prompt_rail;
        self.agent_show_token_counts = d.agent_show_token_counts;
        self.agent_show_session_cost = d.agent_show_session_cost;
        self.agent_show_activity_ticker = d.agent_show_activity_ticker;
        self.agent_show_tool_timings = d.agent_show_tool_timings;
        self.agent_show_heading_hashes = d.agent_show_heading_hashes;
    }

    pub fn agent_binary_override(&self, kind: crate::agent::AgentKind) -> Option<&str> {
        let slot = match kind {
            crate::agent::AgentKind::Emu => &self.agent_emu_binary,
            crate::agent::AgentKind::Omp => &self.agent_omp_binary,
            crate::agent::AgentKind::ClaudeCode => &self.agent_claude_binary,
            crate::agent::AgentKind::Antigravity => &self.agent_antigravity_binary,
            crate::agent::AgentKind::Codex => &self.agent_codex_binary,
            crate::agent::AgentKind::Pi => &self.agent_pi_binary,
        };
        slot.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn set_agent_binary_override(
        &mut self,
        kind: crate::agent::AgentKind,
        value: Option<String>,
    ) {
        let normalized = value
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match kind {
            crate::agent::AgentKind::Emu => self.agent_emu_binary = normalized,
            crate::agent::AgentKind::Omp => self.agent_omp_binary = normalized,
            crate::agent::AgentKind::ClaudeCode => self.agent_claude_binary = normalized,
            crate::agent::AgentKind::Antigravity => self.agent_antigravity_binary = normalized,
            crate::agent::AgentKind::Codex => self.agent_codex_binary = normalized,
            crate::agent::AgentKind::Pi => self.agent_pi_binary = normalized,
        }
    }

    pub fn clamp(&mut self) {
        self.color_adjustments.clamp();
        if self.theme_id.trim().is_empty() {
            self.theme_id = default_theme_dark();
        }
        if self.theme_dark.trim().is_empty() {
            self.theme_dark = default_theme_dark();
        }
        if self.theme_light.trim().is_empty() {
            self.theme_light = default_theme_light();
        }
        self.background_image.path = self.background_image.path.trim().to_string();
        self.background_image.opacity =
            clamp_finite(self.background_image.opacity, 0.24, 0.0, 1.0);
        self.background_image.scrim =
            clamp_finite(self.background_image.scrim, 0.50, 0.0, 0.95);
        self.rail_width = clamp_finite(
            self.rail_width,
            DEFAULT_RAIL_WIDTH,
            MIN_RAIL_WIDTH,
            MAX_RAIL_WIDTH,
        );
        self.chrome_contrast = (clamp_finite(
            self.chrome_contrast,
            DEFAULT_CHROME_CONTRAST,
            MIN_CHROME_CONTRAST,
            MAX_CHROME_CONTRAST,
        ) * 100.0)
            .round()
            / 100.0;
        self.window_opacity = clamp_finite(self.window_opacity, 0.80, 0.20, 1.0);
        self.pane_opacity = clamp_finite(self.pane_opacity, 0.88, 0.10, 1.0);
        self.unfocused_pane_opacity =
            clamp_finite(self.unfocused_pane_opacity, 0.92, 0.50, 1.0);
        self.pane_radius = clamp_finite(self.pane_radius, 0.0, 0.0, 24.0);
        self.pane_padding = clamp_finite(self.pane_padding, 12.0, 4.0, 32.0);
        self.pane_padding_y = clamp_finite(self.pane_padding_y, 12.0, 4.0, 32.0);
        self.pane_margin = clamp_finite(self.pane_margin, 0.0, 0.0, 24.0);
        self.app_zoom =
            (clamp_finite(self.app_zoom, DEFAULT_APP_ZOOM, MIN_APP_ZOOM, MAX_APP_ZOOM) * 100.0)
                .round()
                / 100.0;
        self.font_size = clamp_finite(self.font_size, 13.0, 9.0, 26.0);
        self.line_height_multiplier =
            clamp_finite(self.line_height_multiplier, 1.28, 1.0, 1.8);
        self.scrollback_lines = self.scrollback_lines.clamp(500, 200_000);
        self.scroll_speed_percent = self.scroll_speed_percent.clamp(50, 250);
        if self.semantic_escape_chars.is_empty() {
            self.semantic_escape_chars = DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string();
        }
        self.prompt.sanitize();
        self.files_panel_width = clamp_finite(self.files_panel_width, 224.0, 170.0, 420.0);
        self.companion_panel_width = clamp_finite(
            self.companion_panel_width,
            default_companion_panel_width(),
            240.0,
            560.0,
        );
        self.viewer_font_size = clamp_finite(self.viewer_font_size, 12.0, 10.0, 22.0);
        self.agent_font_size = clamp_finite(
            self.agent_font_size,
            default_agent_font_size(),
            MIN_AGENT_FONT_SIZE,
            MAX_AGENT_FONT_SIZE,
        );
        self.editor_tab_size = match self.editor_tab_size {
            2 | 4 | 8 => self.editor_tab_size,
            _ => 4,
        };
        self.startup_directory = self.startup_directory.trim().to_string();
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
    let val: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse settings {}", path.display()))?;
    let mut settings: AppSettings = serde_json::from_value(val.clone())
        .with_context(|| format!("failed to parse settings {}", path.display()))?;
    // Backward-compatible migration from legacy / removed shadow fields directly via raw JSON.
    if let Some(obj) = val.as_object() {
        if !obj.contains_key("agent_tool_visual_style")
            && obj.get("agent_tool_display").and_then(|v| v.as_str()) == Some("detailed_cards")
        {
            settings.agent_tool_visual_style = AgentToolVisualStyle::FramedCards;
        }
        if !obj.contains_key("agent_subagent_dock_style")
            && obj.get("agent_show_live_workers") == Some(&serde_json::Value::Bool(false))
        {
            settings.agent_subagent_dock_style = AgentSubagentDockStyle::Hidden;
        }
        if !obj.contains_key("agent_thinking_style")
            && obj.get("agent_fold_thinking") == Some(&serde_json::Value::Bool(false))
        {
            settings.agent_thinking_style = AgentThinkingStyle::Narrative;
        }
        let legacy_theme = settings.theme_id.trim();
        if !legacy_theme.is_empty() {
            if !obj.contains_key("theme_dark") && settings.appearance_mode == AppearanceMode::Dark {
                settings.theme_dark = legacy_theme.to_string();
            }
            if !obj.contains_key("theme_light")
                && settings.appearance_mode == AppearanceMode::Light
            {
                settings.theme_light = legacy_theme.to_string();
            }
        }
        if obj.get("rounded_panes") == Some(&serde_json::Value::Bool(false)) {
            settings.pane_radius = 0.0;
            settings.pane_margin = 0.0;
        }
    }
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
    let _ = write_native_prompt_config(&settings.prompt);
    let _ = write_native_prompt_env(&settings.prompt);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_mode_cycles_all_five_cleanly() {
        assert_eq!(LayoutMode::ALL.len(), 5);
        assert_eq!(LayoutMode::Rail.next(), LayoutMode::Float);
        assert_eq!(LayoutMode::Float.next(), LayoutMode::Studio);
        assert_eq!(LayoutMode::Studio.next(), LayoutMode::Dock);
        assert_eq!(LayoutMode::Dock.next(), LayoutMode::Focus);
        assert_eq!(LayoutMode::Focus.next(), LayoutMode::Rail);

        for &mode in LayoutMode::ALL {
            let encoded = serde_json::to_string(&mode).unwrap();
            let decoded: LayoutMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, mode);
        }
        // Legacy removed layout names deserialize gracefully into their closest counterparts
        assert_eq!(serde_json::from_str::<LayoutMode>("\"edge\"").unwrap(), LayoutMode::Rail);
        assert_eq!(serde_json::from_str::<LayoutMode>("\"deck\"").unwrap(), LayoutMode::Studio);
        assert_eq!(serde_json::from_str::<LayoutMode>("\"zen\"").unwrap(), LayoutMode::Focus);

        for &side in RailSide::ALL {
            let encoded = serde_json::to_string(&side).unwrap();
            let decoded: RailSide = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, side);
        }
        assert_eq!(RailSide::Left.toggled(), RailSide::Right);
        assert_eq!(RailSide::Right.toggled(), RailSide::Left);

        for &km in EditorKeymap::ALL {
            let encoded = serde_json::to_string(&km).unwrap();
            let decoded: EditorKeymap = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, km);
        }
        for &am in AgentInterfaceMode::ALL {
            let encoded = serde_json::to_string(&am).unwrap();
            let decoded: AgentInterfaceMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, am);
        }
        for &pm in AgentPermissionMode::ALL {
            let encoded = serde_json::to_string(&pm).unwrap();
            let decoded: AgentPermissionMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, pm);
        }
        for &sm in AgentSandboxMode::ALL {
            let encoded = serde_json::to_string(&sm).unwrap();
            let decoded: AgentSandboxMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, sm);
        }
        for &cs in AgentComposerShape::ALL {
            let encoded = serde_json::to_string(&cs).unwrap();
            let decoded: AgentComposerShape = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, cs);
        }
        for &cl in AgentComposerLayout::ALL {
            let encoded = serde_json::to_string(&cl).unwrap();
            let decoded: AgentComposerLayout = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, cl);
        }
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
        assert_eq!(s.color_adjustments.brightness, 0.35);
        assert_eq!(s.color_adjustments.gamma, 0.70);
        assert_eq!(s.font_size, 26.0);

        save_settings(&path, &s).unwrap();
        let loaded = load_settings(&path).unwrap();
        assert_eq!(loaded, s);
    }

    #[test]
    fn legacy_json_migrations_and_aliases_load_cleanly() {
        let dir = tempfile::tempdir().unwrap();

        // Dark legacy `theme_id` migrates to `theme_dark`; `rounded_panes: false` zeros radius/margin;
        // `"both"` deserializes as `ProgressBar`; unknown removed fields are ignored cleanly.
        let p1 = dir.path().join("legacy-dark.json");
        fs::write(
            &p1,
            r#"{
                "appearance_mode": "dark",
                "theme_id": "tokyo-night",
                "rounded_panes": false,
                "pane_radius": 12.0,
                "pane_margin": 8.0,
                "design_schema_id": "arc-studio",
                "viewer_panel_width": 500.0,
                "agent_fold_finished_work": true,
                "agent_fold_thinking": false,
                "agent_thought_lines": 5,
                "agent_visible_turns": 10,
                "agent_tool_display": "detailed_cards",
                "agent_show_live_workers": false,
                "agent_group_file_reads": false,
                "agent_show_context_ring": false,
                "agent_show_context_line": false,
                "agent_show_provider_icon": false,
                "agent_show_inline_git_chips": false,
                "agent_line_height": 1.7,
                "agent_composer_radius": 20.0,
                "agent_context_bar_style": "both"
            }"#,
        )
        .unwrap();
        let s1 = load_settings(&p1).unwrap();
        assert_eq!(s1.theme_dark, "tokyo-night");
        assert_eq!(s1.theme_light, "alabaster-paper");
        assert_eq!(s1.pane_radius, 0.0);
        assert_eq!(s1.pane_margin, 0.0);
        assert_eq!(s1.agent_context_bar_style, AgentContextBarStyle::ProgressBar);
        assert_eq!(s1.agent_thinking_style, AgentThinkingStyle::Narrative);
        assert_eq!(s1.agent_tool_visual_style, AgentToolVisualStyle::FramedCards);
        assert_eq!(s1.agent_subagent_dock_style, AgentSubagentDockStyle::Hidden);

        // Light legacy `theme_id` migrates to `theme_light`; `rounded_panes: true` keeps radius/margin.
        let p2 = dir.path().join("legacy-light.json");
        fs::write(
            &p2,
            r#"{
                "appearance_mode": "light",
                "theme_id": "solarized-light",
                "rounded_panes": true,
                "pane_radius": 14.0,
                "pane_margin": 10.0
            }"#,
        )
        .unwrap();
        let s2 = load_settings(&p2).unwrap();
        assert_eq!(s2.theme_light, "solarized-light");
        assert_eq!(s2.theme_dark, "obsidian-liquid");
        assert_eq!(s2.pane_radius, 14.0);
        assert_eq!(s2.pane_margin, 10.0);

        // Explicit `theme_dark` is NOT overwritten by legacy `theme_id`.
        let p3 = dir.path().join("explicit-paired.json");
        fs::write(
            &p3,
            r#"{
                "appearance_mode": "dark",
                "theme_id": "old-theme",
                "theme_dark": "nord-frost"
            }"#,
        )
        .unwrap();
        let s3 = load_settings(&p3).unwrap();
        assert_eq!(s3.theme_dark, "nord-frost");
    }

    #[test]
    fn clamp_guards_nan_and_infinity_across_all_f32_fields() {
        let mut s = AppSettings::default();
        s.rail_width = f32::NAN;
        s.chrome_contrast = f32::INFINITY;
        s.window_opacity = f32::NEG_INFINITY;
        s.pane_opacity = f32::NAN;
        s.unfocused_pane_opacity = f32::INFINITY;
        s.pane_radius = f32::NAN;
        s.pane_padding = f32::NEG_INFINITY;
        s.pane_padding_y = f32::NAN;
        s.pane_margin = f32::INFINITY;
        s.app_zoom = f32::NAN;
        s.font_size = f32::NEG_INFINITY;
        s.line_height_multiplier = f32::INFINITY;
        s.files_panel_width = f32::NAN;
        s.companion_panel_width = f32::INFINITY;
        s.viewer_font_size = f32::NAN;
        s.agent_font_size = f32::NEG_INFINITY;
        s.background_image.opacity = f32::NAN;
        s.background_image.scrim = f32::INFINITY;
        s.color_adjustments.brightness = f32::NAN;
        s.color_adjustments.contrast = f32::INFINITY;
        s.color_adjustments.gamma = f32::NEG_INFINITY;
        s.color_adjustments.saturation = f32::NAN;
        s.color_adjustments.vibrance = f32::INFINITY;
        s.color_adjustments.warmth = f32::NEG_INFINITY;

        s.clamp();

        assert_eq!(s.rail_width, DEFAULT_RAIL_WIDTH);
        assert_eq!(s.chrome_contrast, DEFAULT_CHROME_CONTRAST);
        assert_eq!(s.window_opacity, 0.80);
        assert_eq!(s.pane_opacity, 0.88);
        assert_eq!(s.unfocused_pane_opacity, 0.92);
        assert_eq!(s.pane_radius, 0.0);
        assert_eq!(s.pane_padding, 12.0);
        assert_eq!(s.pane_padding_y, 12.0);
        assert_eq!(s.pane_margin, 0.0);
        assert_eq!(s.app_zoom, DEFAULT_APP_ZOOM);
        assert_eq!(s.font_size, 13.0);
        assert_eq!(s.line_height_multiplier, 1.28);
        assert_eq!(s.files_panel_width, 224.0);
        assert_eq!(s.companion_panel_width, default_companion_panel_width());
        assert_eq!(s.viewer_font_size, 12.0);
        assert_eq!(s.agent_font_size, default_agent_font_size());
        assert_eq!(s.background_image.opacity, 0.24);
        assert_eq!(s.background_image.scrim, 0.50);
        assert_eq!(s.color_adjustments, ColorAdjustments::default());

        // Expanded clamp ranges
        s.pane_radius = 24.0;
        s.pane_margin = 24.0;
        s.rail_width = 500.0;
        s.background_image.opacity = 2.0;
        s.background_image.scrim = 1.0;
        s.color_adjustments.brightness = -0.5;
        s.color_adjustments.contrast = 0.5;
        s.color_adjustments.saturation = -1.5;
        s.color_adjustments.warmth = 0.5;
        s.clamp();
        assert_eq!(s.pane_radius, 24.0);
        assert_eq!(s.pane_margin, 24.0);
        assert_eq!(s.rail_width, MAX_RAIL_WIDTH);
        assert_eq!(s.background_image.opacity, 1.0);
        assert_eq!(s.background_image.scrim, 0.95);
        assert_eq!(s.color_adjustments.brightness, -0.35);
        assert_eq!(s.color_adjustments.contrast, 0.35);
        assert_eq!(s.color_adjustments.saturation, -1.0);
        assert_eq!(s.color_adjustments.warmth, 0.35);
    }

    #[test]
    fn appearance_system_mode_and_visual_fingerprint_work() {
        assert!(AppearanceMode::Dark.is_dark(false));
        assert!(AppearanceMode::Dark.is_dark(true));
        assert!(!AppearanceMode::Light.is_dark(true));
        assert!(!AppearanceMode::Light.is_dark(false));
        assert!(AppearanceMode::System.is_dark(true));
        assert!(!AppearanceMode::System.is_dark(false));

        for &mode in AppearanceMode::ALL {
            let enc = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<AppearanceMode>(&enc).unwrap(), mode);
        }
        assert_eq!(
            serde_json::to_string(&AppearanceMode::System).unwrap(),
            "\"system\""
        );
        for &shape in CursorStyleSetting::ALL {
            let enc = serde_json::to_string(&shape).unwrap();
            assert_eq!(serde_json::from_str::<CursorStyleSetting>(&enc).unwrap(), shape);
        }
        assert_eq!(
            serde_json::to_string(&CursorStyleSetting::SoftBlock).unwrap(),
            "\"soft_block\""
        );
        for &ptr in PointerShape::ALL {
            let enc = serde_json::to_string(&ptr).unwrap();
            assert_eq!(serde_json::from_str::<PointerShape>(&enc).unwrap(), ptr);
        }
        for &fit in BackgroundFit::ALL {
            let enc = serde_json::to_string(&fit).unwrap();
            assert_eq!(serde_json::from_str::<BackgroundFit>(&enc).unwrap(), fit);
        }

        let base = AppSettings::default();
        assert_eq!(base.pane_radius, 0.0);
        assert_eq!(base.pane_margin, 0.0);
        assert!(!base.visual_fingerprint_changed(&base));

        // Active theme resolution for System mode
        let mut sys = base.clone();
        sys.appearance_mode = AppearanceMode::System;
        sys.theme_dark = "dracula".to_string();
        sys.theme_light = "alabaster-paper".to_string();
        assert_eq!(sys.active_theme_id(true), "dracula");
        assert_eq!(sys.active_theme_id(false), "alabaster-paper");
        assert!(sys.visual_fingerprint_changed(&base));

        // Visual changes trigger fingerprint
        let mut v = base.clone();
        v.rail_collapsed = true;
        assert!(v.visual_fingerprint_changed(&base));

        let mut v2 = base.clone();
        v2.background_image.opacity = 0.5;
        assert!(v2.visual_fingerprint_changed(&base));

        let mut v3 = base.clone();
        v3.cursor_glide = false;
        assert!(v3.visual_fingerprint_changed(&base));

        let mut v4 = base.clone();
        v4.pointer_shape = PointerShape::Arrow;
        assert!(v4.visual_fingerprint_changed(&base));

        let mut v5 = base.clone();
        v5.prompt.icons = !v5.prompt.icons;
        assert!(v5.visual_fingerprint_changed(&base));

        // Non-visual change does NOT trigger visual fingerprint
        let mut nv = base.clone();
        nv.scrollback_lines = 50_000;
        nv.auto_check_updates = false;
        assert!(!nv.visual_fingerprint_changed(&base));
    }

    #[test]
    fn agent_chat_style_presets_roundtrip_and_differentiate() {
        use std::collections::HashSet;

        assert_eq!(AgentChatStyle::ALL.len(), 8);

        let mut labels = HashSet::new();
        let mut taglines = HashSet::new();
        let mut configs = HashSet::new();

        for &style in AgentChatStyle::ALL {
            let encoded = serde_json::to_string(&style).unwrap();
            let decoded: AgentChatStyle = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, style);

            assert!(labels.insert(style.label()));
            assert!(taglines.insert(style.tagline()));

            let mut s = AppSettings::default();
            style.apply_preset_to(&mut s);
            assert_eq!(s.agent_chat_style, style);

            let fingerprint = (
                s.agent_font_style,
                s.agent_transcript_width,
                s.agent_density,
                s.agent_user_bubble_style,
                s.agent_tool_visual_style,
                s.agent_thinking_style,
                s.agent_composer_shape,
                s.agent_status_bar_style,
            );
            assert!(
                configs.insert(fingerprint),
                "preset {style:?} produced duplicate configuration"
            );
        }

        // Default == Reader == Reset and presets keep agent_fold_work orthogonal.
        let def = AppSettings::default();
        let mut from_reader = AppSettings::default();
        AgentChatStyle::Reader.apply_preset_to(&mut from_reader);
        assert_eq!(def, from_reader);

        let mut switched = AppSettings::default();
        switched.agent_fold_work = false;
        AgentChatStyle::Console.apply_preset_to(&mut switched);
        assert!(!switched.agent_fold_work, "Console preset must not clobber fold_work");
        AgentChatStyle::Zen.apply_preset_to(&mut switched);
        assert!(!switched.agent_fold_work, "Zen preset must not clobber fold_work");
        assert!(!switched.agent_show_heading_hashes, "Zen preset must clear Console hashes");
        assert_eq!(switched.agent_composer_shape, AgentComposerShape::ChatBubble);
        switched.reset_agent_appearance_defaults();
        assert_eq!(switched, def);

        // Raw-JSON migration preserves explicit modern values and migrates absent ones.
        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("legacy.json");
        fs::write(
            &legacy_path,
            r#"{"agent_tool_display":"detailed_cards","agent_show_live_workers":false,"agent_fold_thinking":false}"#,
        )
        .unwrap();
        let migrated = load_settings(&legacy_path).unwrap();
        assert_eq!(migrated.agent_tool_visual_style, AgentToolVisualStyle::FramedCards);
        assert_eq!(migrated.agent_subagent_dock_style, AgentSubagentDockStyle::Hidden);
        assert_eq!(migrated.agent_thinking_style, AgentThinkingStyle::Narrative);

        let explicit_path = dir.path().join("explicit.json");
        fs::write(
            &explicit_path,
            r#"{"agent_tool_display":"detailed_cards","agent_tool_visual_style":"rich_inline"}"#,
        )
        .unwrap();
        let preserved = load_settings(&explicit_path).unwrap();
        assert_eq!(preserved.agent_tool_visual_style, AgentToolVisualStyle::RichInline);

        // Backwards compatibility for the original three serialized variant names.
        assert_eq!(
            serde_json::from_str::<AgentChatStyle>("\"reader\"").unwrap(),
            AgentChatStyle::Reader
        );
        assert_eq!(
            serde_json::from_str::<AgentChatStyle>("\"spine\"").unwrap(),
            AgentChatStyle::Spine
        );
        assert_eq!(
            serde_json::from_str::<AgentChatStyle>("\"console\"").unwrap(),
            AgentChatStyle::Console
        );

        // New Agent customization enums roundtrip cleanly.
        for &v in AgentFontStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentFontStyle>(&enc).unwrap(), v);
        }
        for &v in AgentThinkingStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentThinkingStyle>(&enc).unwrap(), v);
        }
        for &v in AgentToolVisualStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentToolVisualStyle>(&enc).unwrap(), v);
        }
        for &v in AgentSubagentDockStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentSubagentDockStyle>(&enc).unwrap(), v);
        }
        for &v in AgentContextBarStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentContextBarStyle>(&enc).unwrap(), v);
        }
        for &v in AgentStatusBarStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentStatusBarStyle>(&enc).unwrap(), v);
        }
        for &v in AgentUserBubbleStyle::ALL {
            let enc = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<AgentUserBubbleStyle>(&enc).unwrap(), v);
        }

        assert!(AgentFontStyle::Auto.uses_mono(AgentChatStyle::Console));
        assert!(!AgentFontStyle::Auto.uses_mono(AgentChatStyle::Reader));
        assert!(AgentFontStyle::Mono.uses_mono(AgentChatStyle::Reader));
        assert!(!AgentFontStyle::Sans.uses_mono(AgentChatStyle::Console));
    }
}
