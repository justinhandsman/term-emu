use crate::actions::{KEYBINDING_DOCS, KeybindingDoc};
use crate::components::pi_settings_modal::close_pi_settings_transient_ui;
use crate::theme::{
    ACCENT_PRESETS, AppThemeState, BUILTIN_THEMES, ColorThemePack, M3_THEMES, UNIFIED_THEMES,
    UnifiedThemeSpec, active_unified_theme_id, apply_unified_theme, bezel_theme, m3_color_to_hsla,
    rgb_alpha, theme_pack_by_id,
};
use crate::workspace_view::{PaneSurface, WorkspaceView};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{Selection, TextStyle, Theme as BezelTheme, Typeset as _, frame_shadows};
use bezel::ui::color::Swatch;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::table::{self, Column, Width};
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, OPTION_CARD_RADIUS,
    Scaffolding as _, SliderDrag, Status as _, slider_fraction, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, Bounds, ClipboardItem, Context, DragMoveEvent, ElementId,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement,
    Styled, Window, canvas, div, relative, transparent_black,
};
use crate::theme::px;
use m3_color::{
    ColorRole,
    themes::{Contrast as M3Contrast, ThemeMode as M3ThemeMode},
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use term_core::{
    AccentPreset, AgentBackend, AgentConfigKind, AgentConfigScope, AgentDiffStyle, AgentHeaderStyle,
    AgentMode, AgentModelPickerStyle, AgentProtocolMode, AgentSurfaceConfig, AgentSurfacePreset,
    AgentToolDisplayMode,
    AgentTranscriptWidth, AppSettings, AppearanceMode, BellBehavior, CloseOnExit,
    ColorAdjustments, ConfigScope, ContrastLevel, CursorStyleSetting, DEFAULT_CHROME_CONTRAST,
    DEFAULT_SEMANTIC_ESCAPE_CHARS, DiscoveredAgentConfig, EMU_EXTENSIONS, MAX_APP_ZOOM,
    MAX_CHROME_CONTRAST, MIN_APP_ZOOM, MIN_CHROME_CONTRAST, McpServerEntry, McpTransport,
    PiSettingsCategory, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill,
    PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape,
    PromptStyleSpec, ScrollbarVisibility, SkillEntry,
    TerminalPromptSettings, ThinkingVisibility, UiDensity, WindowMaterial, WorkspaceDiagnostics,
    default_session_path, detect_available_backends_with_config, is_emu_extension_enabled,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentsSettingsTab {
    #[default]
    Runtime,
    Surface,
    ModelAndContext,
    InteractionAndTools,
    Providers,
}

impl AgentsSettingsTab {
    pub const ALL: &[Self] = &[
        Self::Runtime,
        Self::Surface,
        Self::ModelAndContext,
        Self::InteractionAndTools,
        Self::Providers,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Runtime => "Runtime",
            Self::Surface => "Surface",
            Self::ModelAndContext => "Model & Context",
            Self::InteractionAndTools => "Tools & Memory",
            Self::Providers => "Providers",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    General,
    Agents,
    #[default]
    Appearance,
    FilesAndEditor,
    Terminal,
    Git,
    Keyboard,
    PluginsAndMcp,
    Sessions,
    Diagnostics,
}

enum SettingsSidebarEntry {
    Heading(&'static str),
    Category(SettingsCategory),
}

impl SettingsCategory {
    const SHORTCUT_CATEGORIES: &[Self] = &[
        Self::General,
        Self::Agents,
        Self::Appearance,
        Self::FilesAndEditor,
        Self::Terminal,
        Self::Git,
        Self::Keyboard,
        Self::PluginsAndMcp,
        Self::Sessions,
    ];

    const APP_GROUP: &[Self] = &[
        Self::General,
        Self::Agents,
        Self::Appearance,
        Self::FilesAndEditor,
        Self::Terminal,
        Self::Git,
        Self::Keyboard,
        Self::PluginsAndMcp,
    ];

    const SYSTEM_GROUP: &[Self] = &[Self::Sessions, Self::Diagnostics];

    fn sidebar_entries() -> impl Iterator<Item = SettingsSidebarEntry> {
        use SettingsSidebarEntry::{Category, Heading};

        std::iter::once(Heading("App"))
            .chain(Self::APP_GROUP.iter().copied().map(Category))
            .chain(std::iter::once(Heading("System")))
            .chain(Self::SYSTEM_GROUP.iter().copied().map(Category))
    }

    fn sidebar_categories() -> impl Iterator<Item = Self> {
        Self::sidebar_entries().filter_map(|entry| match entry {
            SettingsSidebarEntry::Category(cat) => Some(cat),
            SettingsSidebarEntry::Heading(_) => None,
        })
    }

    pub(crate) fn sidebar_scroll_index(self) -> usize {
        Self::sidebar_entries()
            .position(|entry| matches!(entry, SettingsSidebarEntry::Category(cat) if cat == self))
            .expect("settings category has a sidebar row")
    }

    fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Agents => "agents",
            Self::Appearance => "appearance",
            Self::FilesAndEditor => "files-editor",
            Self::Terminal => "terminal",
            Self::Git => "git",
            Self::Keyboard => "keyboard",
            Self::PluginsAndMcp => "plugins-mcp",
            Self::Sessions => "sessions",
            Self::Diagnostics => "diagnostics",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Agents => "Agents",
            Self::Appearance => "Appearance",
            Self::FilesAndEditor => "Files & Editor",
            Self::Terminal => "Terminal",
            Self::Git => "Git",
            Self::Keyboard => "Keyboard",
            Self::PluginsAndMcp => "Plugins & MCP",
            Self::Sessions => "Sessions",
            Self::Diagnostics => "Diagnostics",
        }
    }

    pub(crate) fn sidebar_label(self) -> &'static str {
        self.label()
    }

    fn page_title(self) -> SharedString {
        self.label().into()
    }

    fn glyph(self) -> &'static [u8] {
        match self {
            Self::General => glyph::SlidersHorizontal,
            Self::Agents => glyph::Bot,
            Self::Appearance => glyph::Palette,
            Self::FilesAndEditor => glyph::FileCode,
            Self::Terminal => glyph::Terminal,
            Self::Git => glyph::GitBranch,
            Self::Keyboard => glyph::Keyboard,
            Self::PluginsAndMcp => glyph::Puzzle,
            Self::Sessions => glyph::Layers,
            Self::Diagnostics => glyph::Cpu,
        }
    }

    fn shortcut_number(self) -> Option<usize> {
        Self::SHORTCUT_CATEGORIES
            .iter()
            .position(|&candidate| candidate == self)
            .map(|index| index + 1)
    }
}

/// Range and step specification for a continuous numeric slider setting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderSpec {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl SliderSpec {
    pub const fn new(min: f32, max: f32, step: f32) -> Self {
        Self { min, max, step }
    }

    /// Maps a domain value into `[0.0, 1.0]` along the slider track.
    pub fn fraction_for(self, value: f32) -> f32 {
        let span = self.max - self.min;
        if !span.is_finite() || span <= f32::EPSILON || !value.is_finite() {
            return 0.0;
        }
        ((value - self.min) / span).clamp(0.0, 1.0)
    }

    /// Maps a `[0.0, 1.0]` track fraction back into a clamped, step-snapped domain value.
    pub fn value_for_fraction(self, fraction: f32) -> f32 {
        let span = self.max - self.min;
        if !span.is_finite() || span <= f32::EPSILON {
            return self.min;
        }
        let clamped_f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let raw = self.min + clamped_f * span;
        let snapped = if self.step.is_finite() && self.step > 0.0 {
            let steps = ((raw - self.min) / self.step).round();
            self.min + steps * self.step
        } else {
            raw
        };
        snapped.clamp(self.min, self.max)
    }
}

const SLIDER_WINDOW_OPACITY: SliderSpec = SliderSpec::new(0.12, 1.0, 0.01);
const SLIDER_PANE_OPACITY: SliderSpec = SliderSpec::new(0.0, 1.0, 0.01);
const SLIDER_UNFOCUSED_OPACITY: SliderSpec = SliderSpec::new(0.45, 1.0, 0.01);
const SLIDER_PANE_RADIUS: SliderSpec = SliderSpec::new(0.0, 24.0, 1.0);
const SLIDER_PANE_PADDING: SliderSpec = SliderSpec::new(0.0, 36.0, 1.0);
const SLIDER_PANE_MARGIN: SliderSpec = SliderSpec::new(0.0, 28.0, 1.0);
const SLIDER_FONT_SIZE: SliderSpec = SliderSpec::new(9.0, 28.0, 0.5);
const SLIDER_LINE_HEIGHT: SliderSpec = SliderSpec::new(1.0, 1.8, 0.02);
const SLIDER_IDLE_TIMEOUT_MS: SliderSpec = SliderSpec::new(500.0, 15_000.0, 500.0);
const SLIDER_COLOR_BRIGHTNESS: SliderSpec = SliderSpec::new(-0.30, 0.30, 0.01);
const SLIDER_COLOR_CONTRAST: SliderSpec = SliderSpec::new(-0.30, 0.40, 0.01);
const SLIDER_COLOR_GAMMA: SliderSpec = SliderSpec::new(0.70, 1.40, 0.02);
const SLIDER_COLOR_SATURATION: SliderSpec = SliderSpec::new(-0.50, 0.50, 0.02);
const SLIDER_COLOR_VIBRANCE: SliderSpec = SliderSpec::new(-0.50, 0.50, 0.02);
const SLIDER_COLOR_WARMTH: SliderSpec = SliderSpec::new(-0.30, 0.30, 0.01);
const SLIDER_EDITOR_FONT_SIZE: SliderSpec = SliderSpec::new(10.0, 24.0, 0.5);

/// Typed identity for every searchable individual setting row in Settings Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingRowId {
    // Appearance
    ColorBrightness,
    ColorContrast,
    ColorGamma,
    ColorSaturation,
    ColorVibrance,
    ColorWarmth,
    WindowMaterial,
    OverarchingTheme,
    AppearanceMode,
    AccentColor,
    UiDensity,
    AppZoom,
    ChromeContrast,
    FloatingCards,
    WindowOpacity,
    PaneOpacity,
    UnfocusedPaneOpacity,
    PaneRadius,
    PanePadding,
    PanePaddingY,
    PaneMargin,
    ContrastLevel,
    M3Themes,
    M3SeedHex,
    // Agents (CLI & ACP)
    AgentSurface(AgentSurfaceRowId),
    AgentDefaultBackend,
    AgentProtocolMode,
    AgentPermissionMode,
    AgentCustomPiBinary,
    AgentCustomOmpBinary,
    AgentExtraCliFlags,
    PiSyncJson,
    EmuBundledExtensions,
    AgentAutoFoldTools,
    AgentInlineToolDiffs,
    AgentThinkingVisibility,
    AgentShowPlanWidget,
    AgentShowContextHud,
    AgentShowTokenCost,
    AgentShowAvatarsAndOrb,
    AgentCompactTranscript,
    // Files & Editor
    FilesHiddenDefault,
    FilesHidden,
    EditorFontSize,
    EditorTabSize,
    EditorInsertSpaces,
    EditorWordWrap,
    EditorLineNumbers,
    EditorTrimTrailingWhitespace,
    EditorInsertFinalNewline,
    EditorAutoHideTree,
    SearchCaseSensitive,
    SearchRespectGitignore,
    // Git & Diff
    CollapseUntracked,
    GitAutoRefresh,
    GitConfirmDestructive,
    DiffDefaultSplit,
    DiffRail,
    DiffWordLevel,
    DiffIgnoreWhitespace,
    DiffContextLines,
    // Terminal & Input
    ConfirmPaste,
    FontFamily,
    FontSize,
    LineHeight,
    BoldIsBright,
    CursorShape,
    CursorBlink,
    SmoothScrolling,
    ElasticOverscroll,
    ScrollbarVisibility,
    ThreeFingerSwipes,
    ScrollbackLines,
    ScrollMultiplier,
    ScrollToBottomOnInput,
    NativeProgramSurfaces,
    NativeCommandOutput,
    FoldOutputLongerThan,
    NativeCompletion,
    NativeComposerEditing,
    TerminalIdeComposer,
    AutocorrectInChat,
    NativePrompt,
    PromptPreset,
    PromptCustomGlyph,
    PromptColors,
    PromptFill,
    PromptShape,
    PromptFrame,
    PromptSeparators,
    PromptGitStyle,
    PromptDirectoryStyle,
    PromptIcons,
    PromptClockStyle,
    PromptBlankLine,
    PromptSegments,
    OptionAsMeta,
    CopyOnSelect,
    TrimTrailingWhitespace,
    SemanticEscapeChars,
    // General / Sessions / Diagnostics
    BellBehavior,
    CloseOnExit,
    InheritCwd,
    IdleTimeout,
    DefaultShell,
    RestoreSessionOnLaunch,
    SessionStorage,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSurfaceRowId {
    Presets,
    Header,
    TranscriptWidth,
    ModelPicker,
    ToolDisplay,
    DiffStyle,
}

impl AgentSurfaceRowId {
    const ALL: [Self; 6] = [
        Self::Presets,
        Self::Header,
        Self::TranscriptWidth,
        Self::ModelPicker,
        Self::ToolDisplay,
        Self::DiffStyle,
    ];
}

#[derive(Debug, Clone, Copy)]
struct SettingSearchEntry {
    id: SettingRowId,
    category: SettingsCategory,
    title: &'static str,
    keywords: &'static str,
}

const SETTING_SEARCH_INDEX: &[SettingSearchEntry] = &[
    // Appearance — Color Adjustments & Interface Style
    SettingSearchEntry {
        id: SettingRowId::ColorBrightness,
        category: SettingsCategory::Appearance,
        title: "Brightness",
        keywords: "color adjustments brightness lightness exposure dim bright screen appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::ColorContrast,
        category: SettingsCategory::Appearance,
        title: "Contrast",
        keywords: "color adjustments contrast tone punch readability appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::ColorGamma,
        category: SettingsCategory::Appearance,
        title: "Gamma",
        keywords: "color adjustments gamma curve midtones display calibration appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::ColorSaturation,
        category: SettingsCategory::Appearance,
        title: "Saturation",
        keywords: "color adjustments saturation chroma vivid muted grayscale appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::ColorVibrance,
        category: SettingsCategory::Appearance,
        title: "Vibrance",
        keywords: "color adjustments vibrance smart chroma boost muted colors appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::ColorWarmth,
        category: SettingsCategory::Appearance,
        title: "Warmth",
        keywords: "color adjustments warmth temperature cool blue amber night shift appearance",
    },
    SettingSearchEntry {
        id: SettingRowId::WindowMaterial,
        category: SettingsCategory::Appearance,
        title: "Material",
        keywords: "interface style material liquid glass clear solid vibrancy blur surface backdrop",
    },
    SettingSearchEntry {
        id: SettingRowId::OverarchingTheme,
        category: SettingsCategory::Appearance,
        title: "Shared Theme",
        keywords: "overarching theme preset unified app terminal tokyo night catppuccin mocha rose pine nord dracula gruvbox solarized mono light dark",
    },
    SettingSearchEntry {
        id: SettingRowId::AppearanceMode,
        category: SettingsCategory::Appearance,
        title: "Appearance Mode",
        keywords: "appearance mode dark light theme chrome bezel surface",
    },
    SettingSearchEntry {
        id: SettingRowId::AccentColor,
        category: SettingsCategory::Appearance,
        title: "Accent Color",
        keywords: "accent color swatch tint lavender sky emerald amber rose coral cyan mono",
    },
    SettingSearchEntry {
        id: SettingRowId::UiDensity,
        category: SettingsCategory::Appearance,
        title: "UI Density",
        keywords: "ui density compact normal comfortable spacious gutter sidebar spacing layout",
    },
    SettingSearchEntry {
        id: SettingRowId::AppZoom,
        category: SettingsCategory::Appearance,
        title: "App Zoom",
        keywords: "app zoom scale ui zoom magnify size 100% cmd+ cmd- cmd0 interface",
    },
    SettingSearchEntry {
        id: SettingRowId::ChromeContrast,
        category: SettingsCategory::Appearance,
        title: "Chrome Contrast",
        keywords: "chrome contrast border divider surface readability 70% 100% 140% stepper",
    },
    SettingSearchEntry {
        id: SettingRowId::FloatingCards,
        category: SettingsCategory::Appearance,
        title: "Floating Pane Cards",
        keywords: "floating pane cards rounded flat edge chrome border layout",
    },
    SettingSearchEntry {
        id: SettingRowId::WindowOpacity,
        category: SettingsCategory::Appearance,
        title: "Window Glass Tint",
        keywords: "window glass tint opacity vibrancy blur translucency backdrop alpha",
    },
    SettingSearchEntry {
        id: SettingRowId::PaneOpacity,
        category: SettingsCategory::Appearance,
        title: "Terminal Pane Opacity",
        keywords: "terminal pane opacity background glass alpha surface",
    },
    SettingSearchEntry {
        id: SettingRowId::UnfocusedPaneOpacity,
        category: SettingsCategory::Appearance,
        title: "Unfocused Split Opacity",
        keywords: "unfocused split dim opacity inactive pane focus fade",
    },
    SettingSearchEntry {
        id: SettingRowId::PaneRadius,
        category: SettingsCategory::Appearance,
        title: "Pane Corner Radius",
        keywords: "pane corner radius rounding geometry border px",
    },
    SettingSearchEntry {
        id: SettingRowId::PanePadding,
        category: SettingsCategory::Appearance,
        title: "Inner Terminal Padding (Horizontal)",
        keywords: "inner terminal padding horizontal left right inset spacing panel breathing room layout px",
    },
    SettingSearchEntry {
        id: SettingRowId::PanePaddingY,
        category: SettingsCategory::Appearance,
        title: "Inner Terminal Padding (Vertical)",
        keywords: "inner terminal padding vertical top bottom inset spacing panel breathing room layout px",
    },
    SettingSearchEntry {
        id: SettingRowId::PaneMargin,
        category: SettingsCategory::Appearance,
        title: "Outer Panel Margin",
        keywords: "outer panel margin gutter spacing terminal window edge inset layout px",
    },
    SettingSearchEntry {
        id: SettingRowId::ContrastLevel,
        category: SettingsCategory::Appearance,
        title: "Contrast Level",
        keywords: "contrast standard medium high accessibility hct material surface tint",
    },
    SettingSearchEntry {
        id: SettingRowId::M3Themes,
        category: SettingsCategory::Appearance,
        title: "Material 3 Tint Presets",
        keywords: "material expressive m3 tint preset ocean forest sunset vibrant autumn sage teal spring neutral",
    },
    SettingSearchEntry {
        id: SettingRowId::M3SeedHex,
        category: SettingsCategory::Appearance,
        title: "Dynamic HCT Hex Seed",
        keywords: "dynamic hct seed hex color custom rrggbb material tint",
    },
    // Agents (CLI & ACP)
    SettingSearchEntry {
        id: SettingRowId::AgentDefaultBackend,
        category: SettingsCategory::Agents,
        title: "Default Coding Agent",
        keywords: "agent default runtime backend omp emu pi claude codex gemini agy antigravity opencode harness",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentProtocolMode,
        category: SettingsCategory::Agents,
        title: "Protocol Mode",
        keywords: "agent protocol mode auto acp cli rpc json-rpc stream omp emu pi harness",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentPermissionMode,
        category: SettingsCategory::Agents,
        title: "Default Permission Mode",
        keywords: "agent pi permission mode auto accept edits plan bypass approval safety claude acp",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentCustomPiBinary,
        category: SettingsCategory::Agents,
        title: "Custom pi Binary Path",
        keywords: "agent pi pi.dev custom binary path executable cli omp fallback override",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentCustomOmpBinary,
        category: SettingsCategory::Agents,
        title: "Custom omp Binary Path",
        keywords: "agent custom omp binary path executable cli override",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentExtraCliFlags,
        category: SettingsCategory::Agents,
        title: "Extra CLI Flags",
        keywords: "agent pi extra cli flags args arguments options command omp claude",
    },
    SettingSearchEntry {
        id: SettingRowId::PiSyncJson,
        category: SettingsCategory::Sessions,
        title: "Auto-Sync ~/.omp/agent/config.yml",
        keywords: "pi pi.dev omp config.yml sync settings.json json yaml import export global config",
    },
    SettingSearchEntry {
        id: SettingRowId::EmuBundledExtensions,
        category: SettingsCategory::PluginsAndMcp,
        title: "Bundled Agent Extensions",
        keywords: "emu bundled extensions pack core todo subagents a2a background app surfaces ask permissions policy memory workflows btw goal mcp tools",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::Presets),
        category: SettingsCategory::Agents,
        title: "Surface Presets",
        keywords: "agent surface appearance profile customize layout",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::Header),
        category: SettingsCategory::Agents,
        title: "Header Style",
        keywords: "agent surface header utility buttons top bar chrome",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::TranscriptWidth),
        category: SettingsCategory::Agents,
        title: "Transcript Width",
        keywords: "agent surface reading column composer dock narrow wide full",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::ModelPicker),
        category: SettingsCategory::Agents,
        title: "Model Picker Style",
        keywords: "agent surface model picker popover modal",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::ToolDisplay),
        category: SettingsCategory::Agents,
        title: "Tool Display",
        keywords: "agent surface hide tool activity compact verbose transcript",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentSurface(AgentSurfaceRowId::DiffStyle),
        category: SettingsCategory::Agents,
        title: "Diff Style",
        keywords: "agent surface diff unified side-by-side split changes",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentAutoFoldTools,
        category: SettingsCategory::Agents,
        title: "Auto-Fold Completed Tool Runs",
        keywords: "agent auto fold completed tool runs tern-acp-fold collapse group summary acp",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentInlineToolDiffs,
        category: SettingsCategory::Agents,
        title: "Inline Unified Tool Diffs",
        keywords: "agent inline unified diff diffs edit write tool hunks patch",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentThinkingVisibility,
        category: SettingsCategory::Agents,
        title: "Thinking Blocks",
        keywords: "agent thinking blocks hide hidethinkingblock expand visibility collapsed expanded hidden reasoning trace",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentShowPlanWidget,
        category: SettingsCategory::Agents,
        title: "Live Plan & Todo Checklist",
        keywords: "agent live plan todo checklist widget steps progress acp",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentShowContextHud,
        category: SettingsCategory::Agents,
        title: "Context Chips & Window Meter HUD",
        keywords: "agent context chips window meter hud tokens usage bar",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentShowTokenCost,
        category: SettingsCategory::Agents,
        title: "Token & USD Cost Counters",
        keywords: "agent token tokens usd cost spend price counters usage billing",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentShowAvatarsAndOrb,
        category: SettingsCategory::Agents,
        title: "Animated Orb & Agent Avatars",
        keywords: "agent animated orb avatars visual identity streaming badge",
    },
    SettingSearchEntry {
        id: SettingRowId::AgentCompactTranscript,
        category: SettingsCategory::Agents,
        title: "Compact Transcript Density",
        keywords: "agent compact transcript density spacing tight layout rows",
    },
    // Files & Editor
    SettingSearchEntry {
        id: SettingRowId::FilesHiddenDefault,
        category: SettingsCategory::FilesAndEditor,
        title: "Show Hidden Files by Default",
        keywords: "files dotfiles hidden explorer default global project",
    },
    SettingSearchEntry {
        id: SettingRowId::FilesHidden,
        category: SettingsCategory::FilesAndEditor,
        title: "Show hidden files",
        keywords: "files dotfiles hidden explorer project active workspace",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorFontSize,
        category: SettingsCategory::FilesAndEditor,
        title: "Editor Font Size",
        keywords: "editor font size code text scale px",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorTabSize,
        category: SettingsCategory::FilesAndEditor,
        title: "Tab Size",
        keywords: "editor tab size indent width spaces 2 4 8",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorInsertSpaces,
        category: SettingsCategory::FilesAndEditor,
        title: "Insert Spaces for Tab",
        keywords: "editor insert spaces soft tabs indentation",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorWordWrap,
        category: SettingsCategory::FilesAndEditor,
        title: "Word Wrap",
        keywords: "editor word wrap soft wrap long lines",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorLineNumbers,
        category: SettingsCategory::FilesAndEditor,
        title: "Show Line Numbers",
        keywords: "editor line numbers gutter code",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorTrimTrailingWhitespace,
        category: SettingsCategory::FilesAndEditor,
        title: "Trim Trailing Whitespace on Save",
        keywords: "editor trim trailing whitespace save format",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorInsertFinalNewline,
        category: SettingsCategory::FilesAndEditor,
        title: "Insert Final Newline on Save",
        keywords: "editor insert final newline eof save format",
    },
    SettingSearchEntry {
        id: SettingRowId::EditorAutoHideTree,
        category: SettingsCategory::FilesAndEditor,
        title: "Auto-Hide Embedded File Tree",
        keywords: "editor sidebar tree explorer duplicate auto hide",
    },
    SettingSearchEntry {
        id: SettingRowId::SearchCaseSensitive,
        category: SettingsCategory::FilesAndEditor,
        title: "Case-Sensitive Search by Default",
        keywords: "project search case sensitive ripgrep match",
    },
    SettingSearchEntry {
        id: SettingRowId::SearchRespectGitignore,
        category: SettingsCategory::FilesAndEditor,
        title: "Respect .gitignore in Search",
        keywords: "project search gitignore ignore exclude ripgrep",
    },
    // Git & Diff
    SettingSearchEntry {
        id: SettingRowId::CollapseUntracked,
        category: SettingsCategory::Git,
        title: "Collapse untracked files",
        keywords: "git scm source control untracked",
    },
    SettingSearchEntry {
        id: SettingRowId::GitAutoRefresh,
        category: SettingsCategory::Git,
        title: "Auto-Refresh Git Status",
        keywords: "git scm auto refresh status focus poll",
    },
    SettingSearchEntry {
        id: SettingRowId::GitConfirmDestructive,
        category: SettingsCategory::Git,
        title: "Confirm Destructive Git Actions",
        keywords: "git discard worktree delete force confirm safety",
    },
    SettingSearchEntry {
        id: SettingRowId::DiffDefaultSplit,
        category: SettingsCategory::Git,
        title: "Default Diff Layout",
        keywords: "git diff layout unified split side-by-side",
    },
    SettingSearchEntry {
        id: SettingRowId::DiffRail,
        category: SettingsCategory::Git,
        title: "File rail",
        keywords: "git diff files rail sidebar auto hide",
    },
    SettingSearchEntry {
        id: SettingRowId::DiffWordLevel,
        category: SettingsCategory::Git,
        title: "Word-Level Inline Diffs",
        keywords: "git diff word level highlight inline changes",
    },
    SettingSearchEntry {
        id: SettingRowId::DiffIgnoreWhitespace,
        category: SettingsCategory::Git,
        title: "Ignore Whitespace in Diffs",
        keywords: "git diff ignore whitespace indentation spaces",
    },
    SettingSearchEntry {
        id: SettingRowId::DiffContextLines,
        category: SettingsCategory::Git,
        title: "Diff Context Lines",
        keywords: "git diff context lines hunks surrounding 3 5 10",
    },
    // Terminal — Typography, Cursor, Scrolling, Programs, Prompt & Input
    SettingSearchEntry {
        id: SettingRowId::ConfirmPaste,
        category: SettingsCategory::Terminal,
        title: "Ask before multiline paste",
        keywords: "terminal shell paste clipboard multiline confirm",
    },
    SettingSearchEntry {
        id: SettingRowId::FontFamily,
        category: SettingsCategory::Terminal,
        title: "Font Family",
        keywords: "font family typeface menlo sf mono jetbrains meslo fira cascadia monaco geist typography",
    },
    SettingSearchEntry {
        id: SettingRowId::FontSize,
        category: SettingsCategory::Terminal,
        title: "Font Size",
        keywords: "font size text scale zoom px typography",
    },
    SettingSearchEntry {
        id: SettingRowId::LineHeight,
        category: SettingsCategory::Terminal,
        title: "Line Height",
        keywords: "line height leading vertical spacing cell multiplier typography font",
    },
    SettingSearchEntry {
        id: SettingRowId::BoldIsBright,
        category: SettingsCategory::Terminal,
        title: "Bold Text Uses Bright Colors",
        keywords: "bold bright ansi colors typography font weight",
    },
    SettingSearchEntry {
        id: SettingRowId::CursorShape,
        category: SettingsCategory::Terminal,
        title: "Cursor Shape",
        keywords: "cursor shape block beam bar underline caret terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::CursorBlink,
        category: SettingsCategory::Terminal,
        title: "Blinking Cursor",
        keywords: "cursor blink blinking caret animation",
    },
    SettingSearchEntry {
        id: SettingRowId::SmoothScrolling,
        category: SettingsCategory::Terminal,
        title: "Smooth scrolling",
        keywords: "smooth scrolling ease mouse wheel trackpad animation rows terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::ElasticOverscroll,
        category: SettingsCategory::Terminal,
        title: "Elastic overscroll",
        keywords: "elastic overscroll bounce rubber band spring edges scroll terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::ScrollbarVisibility,
        category: SettingsCategory::Terminal,
        title: "Scrollbar",
        keywords: "scrollbar visibility automatic always never draggable edge scroll terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::ThreeFingerSwipes,
        category: SettingsCategory::Terminal,
        title: "Three-finger swipes",
        keywords: "three finger swipes trackpad gesture peek tabs switch terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::ScrollbackLines,
        category: SettingsCategory::Terminal,
        title: "Scrollback",
        keywords: "scrollback scroll history lines buffer memory terminal",
    },
    SettingSearchEntry {
        id: SettingRowId::ScrollMultiplier,
        category: SettingsCategory::Terminal,
        title: "Scroll speed",
        keywords: "scroll speed multiplier percent wheel trackpad sensitivity",
    },
    SettingSearchEntry {
        id: SettingRowId::ScrollToBottomOnInput,
        category: SettingsCategory::Terminal,
        title: "Scroll to Bottom on Input",
        keywords: "scroll bottom input typing paste snap viewport",
    },
    SettingSearchEntry {
        id: SettingRowId::NativeProgramSurfaces,
        category: SettingsCategory::Terminal,
        title: "Native program surfaces",
        keywords: "native program surfaces tern surface protocol cells views programs",
    },
    SettingSearchEntry {
        id: SettingRowId::NativeCommandOutput,
        category: SettingsCategory::Terminal,
        title: "Native command output",
        keywords: "native command output git ls cargo docker structured views raw programs",
    },
    SettingSearchEntry {
        id: SettingRowId::FoldOutputLongerThan,
        category: SettingsCategory::Terminal,
        title: "Fold output longer than",
        keywords: "fold output longer than lines collapse long command output never programs",
    },
    SettingSearchEntry {
        id: SettingRowId::NativeCompletion,
        category: SettingsCategory::Terminal,
        title: "Native completion",
        keywords: "native completion tab completions popover shell autocomplete programs",
    },
    SettingSearchEntry {
        id: SettingRowId::NativeComposerEditing,
        category: SettingsCategory::Terminal,
        title: "Native composer editing",
        keywords: "native composer editing select shift arrows drag cut copy paste programs",
    },
    SettingSearchEntry {
        id: SettingRowId::TerminalIdeComposer,
        category: SettingsCategory::Terminal,
        title: "Terminal IDE Command Composer",
        keywords: "terminal ide command composer terminaste bottom completions alt-screen auto-hide shell input",
    },
    SettingSearchEntry {
        id: SettingRowId::AutocorrectInChat,
        category: SettingsCategory::General,
        title: "Autocorrect in chat",
        keywords: "autocorrect chat spelling suggestions corrections composer programs",
    },
    SettingSearchEntry {
        id: SettingRowId::NativePrompt,
        category: SettingsCategory::Terminal,
        title: "Native prompt",
        keywords: "native prompt shell zsh bash fish nushell powershell resize smear",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptPreset,
        category: SettingsCategory::Terminal,
        title: "Prompt preset",
        keywords: "prompt preset start from p10k tern lean classic rainbow pure starship spaceship robby russell agnoster catppuccin gruvbox pastel tokyo night",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptCustomGlyph,
        category: SettingsCategory::Terminal,
        title: "Custom prompt symbol",
        keywords: "prompt your own custom glyph symbol caret chevron arrow dollar lambda",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptColors,
        category: SettingsCategory::Terminal,
        title: "Prompt colors",
        keywords: "prompt colors scheme palette tern classic rainbow nord dracula monochrome catppuccin gruvbox tokyo night",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptFill,
        category: SettingsCategory::Terminal,
        title: "Prompt fill",
        keywords: "prompt fill blocks text powerline background style",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptShape,
        category: SettingsCategory::Terminal,
        title: "Prompt shape",
        keywords: "prompt shape rounded pill arrow slanted square chips fade powerline",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptFrame,
        category: SettingsCategory::Terminal,
        title: "Prompt frame",
        keywords: "prompt frame none rounded square two-line connector border",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptSeparators,
        category: SettingsCategory::Terminal,
        title: "Prompt separators",
        keywords: "prompt separators space words dot bar divider",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptGitStyle,
        category: SettingsCategory::Terminal,
        title: "Prompt git style",
        keywords: "prompt git style counts symbols compact branch only git:(main) vcs",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptDirectoryStyle,
        category: SettingsCategory::Terminal,
        title: "Prompt directory style",
        keywords: "prompt directory path full repository last three last only cwd",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptIcons,
        category: SettingsCategory::Terminal,
        title: "Prompt icons",
        keywords: "prompt icons nerd font glyphs on off",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptClockStyle,
        category: SettingsCategory::Terminal,
        title: "Prompt clock",
        keywords: "prompt clock time 24-hour 12-hour seconds timestamp",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptBlankLine,
        category: SettingsCategory::Terminal,
        title: "Prompt blank line",
        keywords: "prompt blank line spacing above prompt newline",
    },
    SettingSearchEntry {
        id: SettingRowId::PromptSegments,
        category: SettingsCategory::Terminal,
        title: "Prompt segments",
        keywords: "prompt segments left right os icon directory git duration node rust python venv context exit status clock host shell",
    },
    SettingSearchEntry {
        id: SettingRowId::OptionAsMeta,
        category: SettingsCategory::Terminal,
        title: "Option Key as Meta (ESC)",
        keywords: "option alt meta esc keyboard emacs vim word jump modifier",
    },
    SettingSearchEntry {
        id: SettingRowId::CopyOnSelect,
        category: SettingsCategory::Terminal,
        title: "Copy on Select",
        keywords: "copy select selection clipboard mouse highlight",
    },
    SettingSearchEntry {
        id: SettingRowId::TrimTrailingWhitespace,
        category: SettingsCategory::Terminal,
        title: "Trim Trailing Whitespace on Copy",
        keywords: "trim trailing whitespace spaces copy clipboard",
    },
    SettingSearchEntry {
        id: SettingRowId::SemanticEscapeChars,
        category: SettingsCategory::Terminal,
        title: "Double-Click Word Delimiters",
        keywords: "double click word delimiter semantic escape chars selection",
    },
    // General, Sessions & Diagnostics
    SettingSearchEntry {
        id: SettingRowId::BellBehavior,
        category: SettingsCategory::Terminal,
        title: "Bell Behavior",
        keywords: "bell alert notification badge flash sound silent bel",
    },
    SettingSearchEntry {
        id: SettingRowId::CloseOnExit,
        category: SettingsCategory::General,
        title: "When Process Exits",
        keywords: "exit close pane process keep open clean always",
    },
    SettingSearchEntry {
        id: SettingRowId::InheritCwd,
        category: SettingsCategory::General,
        title: "Inherit Active Working Directory",
        keywords: "inherit cwd working directory osc 7 tab split path",
    },
    SettingSearchEntry {
        id: SettingRowId::IdleTimeout,
        category: SettingsCategory::General,
        title: "Activity Idle Timeout",
        keywords: "activity idle timeout working duration seconds quiet",
    },
    SettingSearchEntry {
        id: SettingRowId::DefaultShell,
        category: SettingsCategory::Terminal,
        title: "Default Shell",
        keywords: "default shell zsh bash fish nu binary login command",
    },
    SettingSearchEntry {
        id: SettingRowId::RestoreSessionOnLaunch,
        category: SettingsCategory::Sessions,
        title: "Restore Workspaces on Launch",
        keywords: "restore session workspaces tabs launch startup persistence",
    },
    SettingSearchEntry {
        id: SettingRowId::SessionStorage,
        category: SettingsCategory::Sessions,
        title: "Session Storage",
        keywords: "session storage config json file path persistence",
    },
    SettingSearchEntry {
        id: SettingRowId::Diagnostics,
        category: SettingsCategory::Diagnostics,
        title: "Workspace Diagnostics & Processes",
        keywords: "diagnostics process monitor rss cpu memory pid performance",
    },
];

const CURATED_M3_SEEDS: &[(&str, &str, u32)] = &[
    ("Violet", "#6750A4", 0x6750A4),
    ("Emerald", "#006D3B", 0x006D3B),
    ("Sapphire", "#00639B", 0x00639B),
    ("Crimson", "#B3261E", 0xB3261E),
    ("Terracotta", "#9A4522", 0x9A4522),
    ("Amber", "#7D5700", 0x7D5700),
];

const DEFAULT_VISIBLE_SKILLS_CAP: usize = 60;
const SKILL_DESC_MAX_CHARS: usize = 180;

pub fn render_settings_studio(
    workspace: &WorkspaceView,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let bt = bezel_theme(cx);
    let settings = cx.global::<AppThemeState>().settings.clone();
    let defaults = AppSettings::default();
    let raw_query = workspace.settings_search_input.read(cx).value().trim().to_string();
    let search_query = raw_query.to_lowercase();
    let searching = !search_query.is_empty();
    let search_focused = workspace
        .settings_search_input
        .focus_handle(cx)
        .is_focused(window);
    let active_cat = workspace.settings_category;
    let reset_confirm = workspace.settings_reset_confirm;
    let hover_bg = bt.element_hover;

    if workspace.settings_preview_peek {
        return div()
            .id("settings-preview-peek-bar")
            .key_context("Overlay")
            .absolute()
            .top(px(14.0))
            .right(px(18.0))
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(999.0))
            .bg(bt.surface_dialog.opacity(0.95))
            .border_1()
            .border_color(bt.accent.opacity(0.55))
            .shadow(frame_shadows())
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings_preview_peek = false;
                window.focus(&this.settings_focus_handle, cx);
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(glyph::Eye)
                    .size(px(13.5))
                    .text_color(bt.accent),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(bt.text)
                    .child("Previewing workspace · Return to Settings"),
            )
            .into_any_element();
    }

    let (page_title, header_count, content_body) = if searching {
        let (count, pane) = render_search_results_pane(
            workspace,
            &settings,
            &defaults,
            &raw_query,
            &search_query,
            &bt,
            window,
            cx,
        );
        (SharedString::from("Search Results"), Some(count), pane)
    } else {
        let count = match active_cat {
            SettingsCategory::PluginsAndMcp => {
                Some(workspace.settings_mcp_servers.len() + workspace.settings_skills.len())
            }
            SettingsCategory::Keyboard => Some(all_keybinding_docs().len()),
            _ => None,
        };
        (
            active_cat.page_title(),
            count,
            render_category_pane(workspace, active_cat, &settings, &defaults, &bt, window, cx),
        )
    };

    let sidebar_rows = SettingsCategory::sidebar_entries().map(|entry| {
        match entry {
            SettingsSidebarEntry::Category(cat) => {
                let selected = !searching && active_cat == cat;
                let hint = cat.shortcut_number().map(|number| format!("⌘{number}"));
                div()
                    .id(SharedString::from(format!("settings-cat-{}", cat.key())))
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .when(selected, |el| el.bg(bt.accent.opacity(0.16)))
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_settings_category(cat, window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(9.0))
                            .child(
                                bicons::icon(cat.glyph()).size(px(14.0)).text_color(
                                    if selected { bt.accent } else { bt.text_muted },
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if selected { bt.text } else { bt.text_muted })
                                    .child(cat.sidebar_label()),
                            ),
                    )
                    .when_some(hint, |el, hint| {
                        el.child(
                            div()
                                .flex_none()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(if selected {
                                    bt.accent.opacity(0.85)
                                } else {
                                    bt.text_faint
                                })
                                .child(hint),
                        )
                    })
                    .into_any_element()
            }
            SettingsSidebarEntry::Heading(title) => div()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_faint)
                .child(title)
                .into_any_element(),
        }
    });

    let sidebar_scroll = scroll::Viewport::new(
        "settings-sidebar-viewport",
        div()
            .id("settings-sidebar-scroll")
            .w_full()
            .flex_1()
            .min_h_0()
            .px(px(10.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(sidebar_rows),
        Axis::Vertical,
    )
    .track_scroll(&workspace.settings_sidebar_scroll_handle)
    .fill();

    let content_scroll = scroll::Viewport::new(
        "settings-content-viewport",
        div()
            .id("settings-content-scroll")
            .w_full()
            .flex_1()
            .min_h_0()
            .px(px(28.0))
            .py(px(22.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(740.0))
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .pb(px(28.0))
                    .child(content_body),
            ),
        Axis::Vertical,
    )
    .track_scroll(&workspace.settings_scroll_handle)
    .fill();

    div()
        .id("modal-backdrop-settings-studio")
        .key_context("Overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_overlay(window, cx);
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .id("settings-studio-card")
                .track_focus(&workspace.settings_focus_handle)
                .w(px(960.0))
                .h(px(680.0))
                .max_w(relative(0.94))
                .max_h(relative(0.90))
                .rounded(px(BezelTheme::surface_radius()))
                .bg(bt.surface_dialog)
                .border_1()
                .border_color(bt.border)
                .shadow(frame_shadows())
                .font_family(bt.font_sans.clone())
                .overflow_hidden()
                .flex()
                .flex_row()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.settings_focus_handle, cx);
                        cx.stop_propagation();
                    }),
                )
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let ks = &event.keystroke;
                    if ks.key == "escape" && close_pi_settings_transient_ui(0) {
                        window.focus(&this.settings_focus_handle, cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    let allow_arrows = this.settings_focus_handle.is_focused(window)
                        && this.settings_search_input.read(cx).value().trim().is_empty();
                    if let Some(next_cat) = category_for_key_event(
                        &ks.key,
                        ks.modifiers.platform,
                        ks.modifiers.shift,
                        ks.modifiers.alt,
                        ks.modifiers.control,
                        this.settings_category,
                        allow_arrows,
                    ) {
                        this.select_settings_category(next_cat, window, cx);
                        cx.stop_propagation();
                    }
                }))
                // Left Tern Navigation Sidebar (220px)
                .child(
                    div()
                        .w(px(220.0))
                        .h_full()
                        .flex_none()
                        .bg(bt.surface)
                        .border_r_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        // Top: Crisp accent icon badge + "Settings" title
                        .child(
                            div()
                                .px(px(14.0))
                                .pt(px(14.0))
                                .pb(px(10.0))
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    div()
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(7.0))
                                        .bg(bt.accent.opacity(0.16))
                                        .border_1()
                                        .border_color(bt.accent.opacity(0.28))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            bicons::icon(glyph::Settings)
                                                .size(px(14.0))
                                                .text_color(bt.accent),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Settings"),
                                ),
                        )
                        // Sleek rounded Search Settings Input
                        .child(
                            div()
                                .px(px(12.0))
                                .pb(px(8.0))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(32.0))
                                        .px(px(9.0))
                                        .rounded(px(8.0))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(if search_focused {
                                            bt.ring
                                        } else if searching {
                                            bt.border_strong
                                        } else {
                                            bt.border_faint
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            bicons::icon(glyph::Search)
                                                .size(px(13.0))
                                                .text_color(bt.text_faint),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .child(workspace.settings_search_input.clone()),
                                        )
                                        .when(searching, |el| {
                                            el.child(
                                                bt.ghost("settings-clear-search")
                                                    .w(px(18.0))
                                                    .h(px(18.0))
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.settings_search_input.update(
                                                            cx,
                                                            |input, cx| input.clear(cx),
                                                        );
                                                        window.focus(
                                                            &this.settings_focus_handle,
                                                            cx,
                                                        );
                                                        cx.notify();
                                                        cx.stop_propagation();
                                                    }))
                                                    .child(
                                                        bicons::icon(glyph::X)
                                                            .size(px(11.0))
                                                            .text_color(bt.text_muted),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                        // Grouped Category Navigation
                        .child(sidebar_scroll)
                        // Bottom Footer: v0.9 + clickable "{ } settings.json"
                        .child(
                            div()
                                .h(px(40.0))
                                .px(px(12.0))
                                .border_t_1()
                                .border_color(bt.border_faint)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .child("v0.9"),
                                )
                                .child(
                                    div()
                                        .id("settings-open-json")
                                        .px(px(7.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg).text_color(bt.text))
                                        .tooltip(|window, cx| {
                                            Tooltip::text(
                                                "Open settings.json in Code Editor",
                                                window,
                                                cx,
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_settings_json(window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child("{ } settings.json"),
                                ),
                        ),
                )
                // Right Pane: Clean Header + Scrollable Centered Reading Column
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .bg(bt.bg)
                        .flex()
                        .flex_col()
                        // Right Pane Header
                        .child(
                            div()
                                .h(px(56.0))
                                .flex_none()
                                .px(px(28.0))
                                .border_b_1()
                                .border_color(bt.border_faint)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .text_size(px(20.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text)
                                                .truncate()
                                                .child(page_title),
                                        )
                                        .when_some(header_count, |el, count| {
                                            el.child(bt.badge(format!("{count}")))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            bt.button(
                                                if reset_confirm {
                                                    "Confirm Reset?"
                                                } else {
                                                    "Reset"
                                                },
                                                if reset_confirm {
                                                    ButtonStyle::Destructive
                                                } else {
                                                    ButtonStyle::Ghost
                                                },
                                                None,
                                            )
                                            .id("settings-reset-defaults")
                                            .h(px(26.0))
                                            .px(px(8.0))
                                            .flex_row_reverse()
                                            .gap(px(5.0))
                                            .text_style(TextStyle::Caption)
                                            .child(
                                                bicons::icon(glyph::RotateCcw)
                                                    .size(px(12.0))
                                                    .text_color(if reset_confirm {
                                                        bt.on_accent
                                                    } else {
                                                        bt.text_muted
                                                    }),
                                            )
                                            .tooltip(|window, cx| {
                                                Tooltip::text(
                                                    "Reset all settings to defaults",
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.handle_reset_defaults_click(cx);
                                                cx.stop_propagation();
                                            })),
                                        )
                                        .child(
                                            bt.icon_button(glyph::Eye, ButtonStyle::Ghost, None)
                                                .id("settings-preview-peek-btn")
                                                .w(px(28.0))
                                                .h(px(28.0))
                                                .tooltip(|window, cx| {
                                                    Tooltip::text(
                                                        "Preview live workspace behind Settings",
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.settings_preview_peek = true;
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                })),
                                        )
                                        .child(
                                            bt.icon_button(glyph::X, ButtonStyle::Ghost, None)
                                                .id("settings-close-btn")
                                                .w(px(28.0))
                                                .h(px(28.0))
                                                .tooltip(|window, cx| {
                                                    Tooltip::text(
                                                        "Close Settings (Esc)",
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_overlay(window, cx);
                                                    cx.stop_propagation();
                                                })),
                                        ),
                                ),
                        )
                        // Scrollable Body
                        .child(content_scroll),
                ),
        )
        .into_any_element()
}

// =============================================================================
// Category Dispatch & Row-Level Search Engine
// =============================================================================

fn render_category_pane(
    workspace: &WorkspaceView,
    cat: SettingsCategory,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let body = match cat {
        SettingsCategory::General => {
            render_general_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Agents => {
            render_agents_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Appearance => {
            render_appearance_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::FilesAndEditor => {
            render_files_and_editor_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Terminal => {
            render_terminal_input_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Git => {
            render_git_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Keyboard => {
            let all_docs = all_keybinding_docs();
            render_shortcuts_table(&all_docs, bt)
        }
        SettingsCategory::PluginsAndMcp => {
            render_plugins_and_mcp_page(workspace, settings, bt, cx)
        }
        SettingsCategory::Sessions => {
            render_sessions_page(workspace, settings, defaults, bt, window, cx)
        }
        SettingsCategory::Diagnostics => {
            render_diagnostics_page(workspace, settings, defaults, bt, window, cx)
        }
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_search_results_pane(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    raw_query: &str,
    query: &str,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> (usize, AnyElement) {
    let matched_rows = matching_setting_rows(query);
    let matched_agent_configs =
        matching_agent_configs(&workspace.discovered_agent_configs.entries, query);
    let matched_themes = matching_theme_packs(query);
    let matched_mcp = matching_mcp_servers(&workspace.settings_mcp_servers, query);
    let matched_skills = matching_skills(&workspace.settings_skills, query);
    let matched_shortcuts = matching_shortcuts(query);
    let (emu_sections, emu_matches) =
        workspace.render_emu_sections(PiSettingsCategory::default(), query, cx);

    let total_matches = matched_rows.len()
        + matched_agent_configs.len()
        + matched_themes.len()
        + matched_mcp.len()
        + matched_skills.len()
        + matched_shortcuts.len()
        + emu_matches;

    let mut sections: Vec<AnyElement> = Vec::new();

    // Group matched individual setting rows by top-level category into clean inset group_box cards.
    for cat in [
        SettingsCategory::General,
        SettingsCategory::Agents,
        SettingsCategory::Appearance,
        SettingsCategory::FilesAndEditor,
        SettingsCategory::Terminal,
        SettingsCategory::Git,
        SettingsCategory::PluginsAndMcp,
        SettingsCategory::Sessions,
        SettingsCategory::Diagnostics,
    ] {
        let cat_rows: Vec<SettingRowId> = matched_rows
            .iter()
            .copied()
            .filter(|&row_id| row_category(row_id) == cat)
            .collect();
        if !cat_rows.is_empty() {
            let rendered_rows: Vec<AnyElement> = cat_rows
                .into_iter()
                .enumerate()
                .map(|(idx, row_id)| {
                    render_setting_row_by_id(
                        workspace,
                        row_id,
                        idx == 0,
                        settings,
                        defaults,
                        bt,
                        window,
                        cx,
                    )
                })
                .collect();
            sections.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(bt.field_label(cat.label()))
                    .child(bt.group_box().children(rendered_rows))
                    .into_any_element(),
            );
        }
    }

    if !emu_sections.is_empty() {
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(bt.field_label("Agent Options"))
                .children(emu_sections)
                .into_any_element(),
        );
    }

    // Matched Discovered Agent Config Files
    if !matched_agent_configs.is_empty() {
        let rows: Vec<AnyElement> = matched_agent_configs
            .into_iter()
            .enumerate()
            .map(|(idx, entry)| render_discovered_agent_config_row(entry, idx, bt, cx))
            .collect();
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("Discovered Emu & Claude ACP Config Files"))
                .child(bt.group_box().children(rows))
                .into_any_element(),
        );
    }

    // Matched Terminal Color Schemes
    if !matched_themes.is_empty() {
        sections.push(render_theme_scheme_grid(&matched_themes, settings, bt, cx));
    }

    // Matched MCP Servers (or empty MCP section when explicitly querying "mcp")
    if !matched_mcp.is_empty() {
        let project_root = workspace
            .model
            .active_space()
            .map(|s| s.root_dir.clone());
        let rows: Vec<AnyElement> = matched_mcp
            .into_iter()
            .enumerate()
            .map(|(idx, server)| {
                render_mcp_server_row(server, idx == 0, project_root.as_deref(), bt, cx)
            })
            .collect();
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("MCP Servers"))
                .child(bt.group_box().children(rows))
                .into_any_element(),
        );
    } else if workspace.settings_mcp_servers.is_empty()
        && matches_query_tokens(query, "mcp model context protocol server")
    {
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("MCP Servers"))
                .child(bt.group_box().child(bt.empty_state(
                    glyph::Server,
                    "No MCP servers configured",
                    "Define servers in <project>/.mcp.json or ~/.claude.json.",
                )))
                .into_any_element(),
        );
    }

    // Matched Skills (uncapped when filtered, or empty section when explicitly querying "skill")
    if !matched_skills.is_empty() {
        let rows: Vec<AnyElement> = matched_skills
            .into_iter()
            .enumerate()
            .map(|(idx, skill)| render_skill_row(skill, idx == 0, bt, cx))
            .collect();
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label(format!("Installed Skills ({})", rows.len())))
                .child(bt.group_box().children(rows))
                .into_any_element(),
        );
    } else if workspace.settings_skills.is_empty()
        && matches_query_tokens(query, "skill skills agent workflow")
    {
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("Installed Skills (SKILL.md)"))
                .child(bt.group_box().child(bt.empty_state(
                    glyph::Wrench,
                    "No SKILL.md skills discovered",
                    "Add workflows under .agents/skills/<name>/SKILL.md or ~/.claude/skills/<name>/SKILL.md.",
                )))
                .into_any_element(),
        );
    }

    // Matched Shortcuts
    if !matched_shortcuts.is_empty() {
        sections.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("Keyboard Shortcuts"))
                .child(render_shortcuts_table(&matched_shortcuts, bt))
                .into_any_element(),
        );
    }

    if sections.is_empty() {
        sections.push(
            bt.empty_state(
                glyph::Search,
                format!("No settings match \"{raw_query}\""),
                "Try searching for pi, thinking, compaction, retry, steer, transport, omp, acp, cursor, opacity, font, mcp, or a shortcut.",
            )
            .into_any_element(),
        );
    }

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(
            div()
                .text_size(px(12.5))
                .text_color(bt.text_muted)
                .child(format!("Matching settings for \"{raw_query}\"")),
        )
        .children(sections)
        .into_any_element();
    (total_matches, body)
}

// =============================================================================
// Page 1: Appearance (Overarching Theme -> Whole App Colors -> Terminal)
// =============================================================================

fn render_overarching_theme_selector(
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let active_id = active_unified_theme_id(settings);
    let hover_bg = bt.element_hover;

    let mut grid_rows: Vec<AnyElement> = Vec::new();
    for chunk in UNIFIED_THEMES.chunks(3) {
        let mut row = div().w_full().flex().items_stretch().gap(px(8.0));
        for spec in chunk {
            let active = active_id == Some(spec.id);
            let spec_copy: UnifiedThemeSpec = *spec;
            let pack = theme_pack_by_id(spec.terminal_theme_id);
            let chrome_bg = rgb_alpha(spec.chrome_preview_rgb, 0xff);
            let surface_bg = rgb_alpha(spec.surface_preview_rgb, 0xff);
            let accent_col = rgb_alpha(spec.accent_preview_rgb, 0xff);
            let term_bg = rgb_alpha(pack.pane_bg_rgb, 0xff);
            let mode_tag = match spec.appearance_mode {
                AppearanceMode::Dark => "Dark",
                AppearanceMode::Light => "Light",
            };

            row = row.child(
                div()
                    .id(SharedString::from(format!("unified-theme-{}", spec.id)))
                    .flex_1()
                    .min_w_0()
                    .p(px(9.0))
                    .rounded(px(OPTION_CARD_RADIUS))
                    .bg(if active {
                        bt.accent.opacity(0.11)
                    } else {
                        bt.surface_card
                    })
                    .border_1()
                    .border_color(if active {
                        bt.accent
                    } else {
                        bt.border_faint
                    })
                    .cursor_pointer()
                    .hover(move |s| {
                        if active {
                            s
                        } else {
                            s.bg(hover_bg.opacity(0.65))
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mutate_settings(|s| apply_unified_theme(s, &spec_copy), cx);
                        cx.stop_propagation();
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    // Dual preview: Left = App chrome + surface + accent; Right = Terminal ANSI
                    .child(
                        div()
                            .w_full()
                            .h(px(34.0))
                            .rounded(px(6.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .child(
                                // App Chrome & Surface half
                                div()
                                    .flex_1()
                                    .h_full()
                                    .bg(chrome_bg)
                                    .p(px(4.0))
                                    .flex()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .h_full()
                                            .rounded(px(3.0))
                                            .bg(surface_bg)
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .w(px(8.0))
                                                    .h(px(3.0))
                                                    .rounded_full()
                                                    .bg(accent_col),
                                            )
                                            .child(
                                                div()
                                                    .w(px(8.0))
                                                    .h(px(2.0))
                                                    .rounded_full()
                                                    .bg(accent_col.opacity(0.35)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .h_full()
                                            .rounded(px(3.0))
                                            .bg(surface_bg)
                                            .p(px(4.0))
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .w(px(22.0))
                                                    .h(px(3.0))
                                                    .rounded_full()
                                                    .bg(accent_col),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(2.0))
                                                    .rounded_full()
                                                    .bg(accent_col.opacity(0.28)),
                                            ),
                                    ),
                            )
                            .child(
                                // Terminal ANSI half
                                div()
                                    .w(px(42.0))
                                    .h_full()
                                    .bg(term_bg)
                                    .px(px(5.0))
                                    .py(px(5.0))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .w(px(20.0))
                                            .h(px(3.0))
                                            .rounded_full()
                                            .bg(rgb_alpha(pack.ansi[2], 0xff)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.5))
                                            .child(
                                                div()
                                                    .size(px(4.5))
                                                    .rounded_full()
                                                    .bg(rgb_alpha(pack.ansi[1], 0xff)),
                                            )
                                            .child(
                                                div()
                                                    .size(px(4.5))
                                                    .rounded_full()
                                                    .bg(rgb_alpha(pack.ansi[3], 0xff)),
                                            )
                                            .child(
                                                div()
                                                    .size(px(4.5))
                                                    .rounded_full()
                                                    .bg(rgb_alpha(pack.ansi[4], 0xff)),
                                            )
                                            .child(
                                                div()
                                                    .size(px(4.5))
                                                    .rounded_full()
                                                    .bg(rgb_alpha(pack.ansi[5], 0xff)),
                                            ),
                                    ),
                            ),
                    )
                    // Title + Mode tag
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if active { bt.accent } else { bt.text })
                                    .child(spec.name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(bt.surface_raised.opacity(0.65))
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(mode_tag),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .child(spec.subtitle),
                    ),
            );
        }
        for _ in chunk.len()..3 {
            row = row.child(div().flex_1().min_w_0());
        }
        grid_rows.push(row.into_any_element());
    }

    let badge_text = active_id
        .and_then(|id| UNIFIED_THEMES.iter().find(|s| s.id == id))
        .map(|s| s.name)
        .unwrap_or("Custom Mix");

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(bt.field_label("Shared Theme"))
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .child("Sets the theme for the app, terminal, and Emu chat. Customize chat separately under Chat Appearance."),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(bt.accent.opacity(0.14))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.accent)
                        .child(badge_text),
                ),
        )
        .children(grid_rows)
        .into_any_element()
}

fn render_general_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let agent_defaults_section = tern_section(
        "Coding Agent Defaults",
        vec![
            render_agent_default_backend_row(true, settings, defaults, bt, cx),
            render_agent_protocol_mode_row(false, settings, defaults, bt, cx),
            render_agent_permission_mode_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let workspace_behavior_section = tern_section(
        "Workspace & Behavior",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::RestoreSessionOnLaunch,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_inherit_cwd_row(false, settings, defaults, bt, cx),
            render_close_on_exit_row(false, settings, defaults, bt, cx),
            render_idle_timeout_row(false, settings, defaults, bt, cx),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ConfirmPaste,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_autocorrect_in_chat_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(agent_defaults_section)
        .child(workspace_behavior_section)
        .into_any_element()
}

fn render_appearance_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let all_packs: Vec<&'static ColorThemePack> = BUILTIN_THEMES.iter().collect();
    let color_adj_modified = !settings.color_adjustments.is_default();

    let color_adjustments_section = tern_section_with_header(
        "Color adjustments",
        color_adj_modified.then(|| {
            bt.button("Reset Colors", ButtonStyle::Ghost, None)
                .id("settings-reset-color-adjustments")
                .h(px(24.0))
                .px(px(8.0))
                .text_style(TextStyle::Caption)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mutate_settings(|s| s.color_adjustments = ColorAdjustments::default(), cx);
                    cx.stop_propagation();
                }))
                .into_any_element()
        }),
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorBrightness,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorContrast,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorGamma,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorSaturation,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorVibrance,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ColorWarmth,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    let interface_style_section = tern_section(
        "Interface style",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::WindowMaterial,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::AppearanceMode,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::WindowOpacity,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::PaneOpacity,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::UnfocusedPaneOpacity,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::UiDensity,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::AppZoom,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::ChromeContrast,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::FloatingCards,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::PaneRadius,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::PanePadding,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::PanePaddingY,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::PaneMargin,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        // 1. Color adjustments (live Brightness / Contrast / Gamma / Saturation / Vibrance / Warmth)
        .child(color_adjustments_section)
        // 2. Interface style (Material, Mode, Opacity, Density, Zoom, Geometry)
        .child(interface_style_section)
        // 3. Themes & Accents
        .child(render_overarching_theme_selector(settings, bt, cx))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.field_label("Surface Tint & Accent"))
                .child(
                    bt.group_box()
                        .child(render_setting_row_by_id(
                            workspace,
                            SettingRowId::M3Themes,
                            true,
                            settings,
                            defaults,
                            bt,
                            window,
                            cx,
                        ))
                        .child(render_setting_row_by_id(
                            workspace,
                            SettingRowId::M3SeedHex,
                            false,
                            settings,
                            defaults,
                            bt,
                            window,
                            cx,
                        ))
                        .child(render_setting_row_by_id(
                            workspace,
                            SettingRowId::AccentColor,
                            false,
                            settings,
                            defaults,
                            bt,
                            window,
                            cx,
                        ))
                        .child(render_setting_row_by_id(
                            workspace,
                            SettingRowId::ContrastLevel,
                            false,
                            settings,
                            defaults,
                            bt,
                            window,
                            cx,
                        )),
                ),
        )
        // 4. Terminal Appearance (Preview + ANSI Scheme Override)
        .child(
            div()
                .w_full()
                .pt(px(6.0))
                .border_t_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(bt.field_label("Terminal Color Scheme"))
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .child("Live terminal preview and ANSI color scheme override"),
                        ),
                )
                .child(render_live_preview_card(settings, bt))
                .child(render_theme_scheme_grid(&all_packs, settings, bt, cx)),
        )
        .into_any_element()
}

fn render_live_preview_card(settings: &AppSettings, bt: &BezelTheme) -> AnyElement {
    let pack = theme_pack_by_id(&settings.theme_id);
    let (green, blue, cyan, yellow, red, term_fg, pane_bg, cursor_color, selection_bg) =
        if bt.appearance.is_dark() {
            let green = if settings.bold_is_bright {
                rgb_alpha(pack.ansi[10], 0xff)
            } else {
                rgb_alpha(pack.ansi[2], 0xff)
            };
            (
                green,
                rgb_alpha(pack.ansi[4], 0xff),
                rgb_alpha(pack.ansi[6], 0xff),
                rgb_alpha(pack.ansi[3], 0xff),
                rgb_alpha(pack.ansi[1], 0xff),
                rgb_alpha(pack.term_fg, 0xff),
                bt.terminal_bg.opacity(settings.pane_opacity),
                rgb_alpha(pack.cursor_rgb, 0xff),
                rgb_alpha(pack.selection_rgb, 0x48),
            )
        } else {
            let green = if settings.bold_is_bright {
                bt.terminal_ansi[10]
            } else {
                bt.terminal_ansi[2]
            };
            (
                green,
                bt.terminal_ansi[4],
                bt.terminal_ansi[6],
                bt.terminal_ansi[3],
                bt.terminal_ansi[1],
                bt.text,
                bt.terminal_bg.opacity(settings.pane_opacity),
                bt.caret,
                bt.selection,
            )
        };
    let preview_font = if settings.font_family.trim().is_empty() {
        bt.font_mono.clone()
    } else {
        SharedString::from(settings.font_family.clone())
    };
    let preview_font_size = px(settings.font_size.clamp(11.0, 17.0));

    let cursor_indicator = match settings.cursor_shape {
        CursorStyleSetting::Block => div()
            .w(px(7.5))
            .h(px(14.0))
            .rounded(px(1.5))
            .bg(cursor_color),
        CursorStyleSetting::Beam => div()
            .w(px(2.0))
            .h(px(14.0))
            .rounded(px(1.0))
            .bg(cursor_color),
        CursorStyleSetting::Underline => div()
            .w(px(8.0))
            .h(px(14.0))
            .flex()
            .items_end()
            .child(div().w_full().h(px(2.0)).bg(cursor_color)),
    };

    let preview_radius = if settings.floating_cards {
        px(settings.pane_radius.clamp(0.0, BezelTheme::surface_radius()))
    } else {
        px(0.0)
    };
    let preview_margin = px(settings.pane_margin.clamp(0.0, 20.0));
    let preview_pad_x = px(settings.pane_padding.clamp(0.0, 24.0));
    let preview_pad_y = px(settings.pane_padding_y.clamp(0.0, 24.0));

    let preview_card = div()
        .w_full()
        .overflow_hidden()
        .px(preview_pad_x)
        .py(preview_pad_y)
        .rounded(preview_radius)
        .bg(pane_bg)
        .border_1()
        .border_color(bt.border_strong)
        .font_family(preview_font)
        .text_size(preview_font_size)
        .flex()
        .flex_col()
        .gap(px((settings.line_height_multiplier - 1.0) * 14.0 + 4.0))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(green)
                                .child("➜"),
                        )
                        .child(div().text_color(cyan).child("~/term-emu"))
                        .child(
                            div()
                                .text_color(bt.accent)
                                .font_weight(FontWeight::MEDIUM)
                                .child("(main)"),
                        )
                        .child(div().text_color(term_fg).child("cargo test --workspace"))
                        .child(cursor_indicator),
                )
                .child(
                    div()
                        .flex_none()
                        .pl(px(8.0))
                        .font_family(bt.font_sans.clone())
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(pack.name),
                ),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(green)
                        .child("ok 106 passed"),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .rounded(px(3.0))
                        .bg(selection_bg)
                        .text_color(term_fg)
                        .child("selection"),
                )
                .child(div().text_color(blue).child("info"))
                .child(div().text_color(yellow).child("warn"))
                .child(div().text_color(red).child("err")),
        );

    div()
        .w_full()
        .overflow_hidden()
        .p(preview_margin)
        .rounded(px(BezelTheme::panel_radius()))
        .bg(bt.band)
        .border_1()
        .border_color(bt.border_faint)
        .child(preview_card)
        .into_any_element()
}

fn render_theme_scheme_grid(
    packs: &[&'static ColorThemePack],
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    for pair in packs.chunks(2) {
        let mut row_el = bt.option_card_row();
        for &pack in pair {
            let active = settings.theme_id == pack.id;
            let pack_id = pack.id;
            let preview = render_theme_option_preview(pack, active, bt);
            row_el = row_el.child(
                bt.option_card(pack.name, active, preview)
                    .id(SharedString::from(format!("theme-option-{pack_id}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mutate_settings(|s| s.theme_id = pack_id.to_string(), cx);
                        cx.stop_propagation();
                    })),
            );
        }
        if pair.len() == 1 {
            row_el = row_el.child(div().flex_1().min_w_0());
        }
        rows.push(row_el.into_any_element());
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(bt.field_label("Terminal Color Scheme"))
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .child("Terminal ANSI Palette — colors inside terminal panes"),
                ),
        )
        .children(rows)
        .into_any_element()
}

fn render_theme_option_preview(
    pack: &'static ColorThemePack,
    active: bool,
    bt: &BezelTheme,
) -> AnyElement {
    let bg = rgb_alpha(pack.pane_bg_rgb, 0xff);
    let fg = rgb_alpha(pack.term_fg, 0xff);
    let accent = rgb_alpha(pack.default_accent, 0xff);
    let green = rgb_alpha(pack.ansi[2], 0xff);
    let cyan = rgb_alpha(pack.ansi[6], 0xff);
    let yellow = rgb_alpha(pack.ansi[3], 0xff);
    let muted = rgb_alpha(pack.text_muted, 0xff);

    div()
        .size_full()
        .rounded(px(OPTION_CARD_RADIUS))
        .bg(bg)
        .p(px(12.0))
        .flex()
        .flex_col()
        .justify_between()
        // Mini chrome bar
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().size(px(7.0)).rounded_full().bg(rgb_alpha(pack.ansi[1], 0xdd)))
                        .child(div().size(px(7.0)).rounded_full().bg(rgb_alpha(pack.ansi[3], 0xdd)))
                        .child(div().size(px(7.0)).rounded_full().bg(rgb_alpha(pack.ansi[2], 0xdd))),
                )
                .when(active, |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(accent.opacity(0.22))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent)
                            .child("Active"),
                    )
                }),
        )
        // Mini terminal prompt lines
        .child(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().text_color(green).child("➜"))
                        .child(div().text_color(cyan).child("~/app"))
                        .child(div().text_color(fg).child("git status")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_color(yellow).child("M"))
                        .child(div().text_color(muted).truncate().child(pack.subtitle)),
                ),
        )
        // 8 ANSI swatch dots
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .children(
                    (1..=6)
                        .chain(std::iter::once(10))
                        .chain(std::iter::once(14))
                        .map(|idx| {
                            div()
                                .size(px(9.0))
                                .rounded_full()
                                .bg(rgb_alpha(pack.ansi[idx], 0xff))
                        }),
                ),
        )
        .into_any_element()
}

// =============================================================================
// Agent Runtime & Display
// =============================================================================

fn render_agents_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let discovery = &workspace.discovered_agent_configs;
    let total_entries = discovery.entries.len();
    let found_entries = discovery.entries.iter().filter(|e| e.exists).count();
    let count_label = if workspace.settings_agent_configs_loading {
        "Scanning…".to_string()
    } else {
        format!("{found_entries}/{total_entries} found")
    };
    let agents_is_default = settings.agent_config == defaults.agent_config
        && settings.agent_surface == defaults.agent_surface;

    let agent_surface_section = render_agent_surface_section(settings, defaults, bt, cx);

    let runtime_section = tern_section_with_header(
        "Runtime",
        Some(
            bt.button(
                if workspace.settings_agent_reset_confirm {
                    "Confirm Agent Reset?"
                } else {
                    "Reset All Agent Settings"
                },
                if workspace.settings_agent_reset_confirm {
                    ButtonStyle::Destructive
                } else {
                    ButtonStyle::Ghost
                },
                None,
            )
                .id("settings-reset-agents-btn")
                .h(px(24.0))
                .px(px(8.0))
                .text_style(TextStyle::Caption)
                .when(agents_is_default, |btn| btn.opacity(0.5))
                .tooltip(|window, cx| {
                    Tooltip::text("Reset all agent settings, including Emu preferences", window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.settings_agent_reset_confirm) {
                        this.settings_reset_category(SettingsCategory::Agents, cx);
                    } else {
                        this.settings_reset_confirm = false;
                        this.settings_agent_reset_confirm = true;
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
        ),
        vec![
            render_agent_default_backend_row(true, settings, defaults, bt, cx),
            render_agent_protocol_mode_row(false, settings, defaults, bt, cx),
            render_agent_permission_mode_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let mut config_list_rows: Vec<AnyElement> = discovery
        .entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| render_discovered_agent_config_row(entry, idx, bt, cx))
        .collect();
    if config_list_rows.is_empty() {
        config_list_rows.push(
            div()
                .px(px(12.0))
                .py(px(14.0))
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child("No Emu or ACP config files scanned yet. Click Refresh to inspect.")
                .into_any_element(),
        );
    }

    let discovered_configs_row = tern_stacked_row(
        "discovered-agent-configs",
        false,
        "Discovered Emu & ACP configs",
        format!(
            "{count_label} · ~/.omp/agent/config.yml, ~/.pi/agent/settings.json, ~/.claude, CLAUDE.md, AGENTS.md"
        ),
        false,
        None::<fn(&gpui::ClickEvent, &mut Window, &mut App)>,
        Some(
            bt.button("Refresh", ButtonStyle::Ghost, None)
                .id("settings-refresh-agent-configs")
                .h(px(26.0))
                .px(px(8.0))
                .flex_row_reverse()
                .gap(px(5.0))
                .text_style(TextStyle::Caption)
                .child(
                    bicons::icon(glyph::RefreshCw)
                        .size(px(12.0))
                        .text_color(bt.text_muted),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_agent_configs(cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
        ),
        div()
            .w_full()
            .rounded(px(9.0))
            .bg(bt.surface_raised.opacity(0.4))
            .border_1()
            .border_color(bt.border_faint)
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(config_list_rows)
            .into_any_element(),
        bt,
    );

    let emu_bundled_extensions_section = tern_section(
        "Bundled Emu Extensions",
        render_emu_bundled_extension_rows(settings, bt, cx),
        bt,
    );

    let runtime_paths_section = tern_section(
        "Runtime Paths & Flags",
        vec![
            render_agent_pi_binary_row(workspace, true, settings, defaults, bt, window, cx),
            render_agent_omp_binary_row(workspace, false, settings, defaults, bt, window, cx),
            render_agent_extra_flags_row(workspace, false, settings, defaults, bt, window, cx),
        ],
        bt,
    );

    let config_section = tern_section(
        "Config Files & Sync",
        vec![
            render_pi_sync_json_row(workspace, true, settings, defaults, bt, cx),
            discovered_configs_row,
        ],
        bt,
    );

    let transcript_section = tern_section(
        "Transcript Display",
        vec![
            render_agent_auto_fold_row(true, settings, defaults, bt, cx),
            render_agent_inline_diffs_row(false, settings, defaults, bt, cx),
            render_agent_thinking_visibility_row(false, settings, defaults, bt, cx),
            render_agent_show_plan_row(false, settings, defaults, bt, cx),
            render_agent_show_context_hud_row(false, settings, defaults, bt, cx),
            render_agent_show_token_cost_row(false, settings, defaults, bt, cx),
            render_agent_show_avatars_orb_row(false, settings, defaults, bt, cx),
            render_agent_compact_transcript_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let active_tab = workspace.settings_agents_tab;
    let hover_bg = bt.element_hover;
    let tab_bar = div()
        .w_full()
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(bt.surface_raised.opacity(0.6))
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .items_center()
        .gap(px(3.0))
        .children(AgentsSettingsTab::ALL.iter().copied().map(|tab| {
            let selected = tab == active_tab;
            div()
                .id(SharedString::from(format!("settings-agents-tab-{}", tab.label())))
                .flex_1()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(selected, |el| {
                    el.bg(bt.surface_dialog)
                        .border_1()
                        .border_color(bt.border)
                })
                .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_agents_tab = tab;
                    this.settings_scroll_handle.scroll_to_item(0);
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { bt.text } else { bt.text_muted })
                        .truncate()
                        .child(tab.label()),
                )
        }));

    let mut page = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(tab_bar);

    match active_tab {
        AgentsSettingsTab::Runtime => {
            page = page
                .child(runtime_section)
                .child(runtime_paths_section)
                .child(config_section);
        }
        AgentsSettingsTab::Surface => {
            page = page
                .child(agent_surface_section)
                .child(transcript_section);
        }
        AgentsSettingsTab::ModelAndContext => {
            let (model_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Model, "", cx);
            let (context_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Context, "", cx);
            let (memory_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Memory, "", cx);
            page = page
                .children(model_sections)
                .children(context_sections)
                .children(memory_sections);
        }
        AgentsSettingsTab::InteractionAndTools => {
            let (interaction_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Interaction, "", cx);
            let (tools_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Tools, "", cx);
            let (tasks_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Tasks, "", cx);
            page = page
                .children(interaction_sections)
                .children(tools_sections)
                .children(tasks_sections);
        }
        AgentsSettingsTab::Providers => {
            let (provider_sections, _) =
                workspace.render_emu_sections(PiSettingsCategory::Providers, "", cx);
            page = page.children(provider_sections);
        }
    }

    let _ = emu_bundled_extensions_section;
    page.into_any_element()
}

fn mutate_agent_surface_setting(
    workspace: &mut WorkspaceView,
    mutate: impl FnOnce(&mut AgentSurfaceConfig),
    cx: &mut Context<WorkspaceView>,
) {
    workspace.mutate_settings(
        |s| {
            mutate(&mut s.agent_surface);
            s.agent_surface.sanitize();
            s.agent_surface.preset = s.agent_surface.matching_preset();
            s.agent_surface
                .sync_to_pi_appearance(&mut s.agent_config.pi.appearance);
            s.agent_config.sanitize();
        },
        cx,
    );
}

fn render_agent_surface_section(
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let rows = AgentSurfaceRowId::ALL
        .into_iter()
        .enumerate()
        .map(|(index, row)| render_agent_surface_row(row, index == 0, settings, defaults, bt, cx))
        .collect();
    tern_section("Agent Surface & Visual Style", rows, bt)
}

fn render_agent_surface_row(
    row: AgentSurfaceRowId,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let surface = &settings.agent_surface;
    let def = &defaults.agent_surface;
    match row {
        AgentSurfaceRowId::Presets => render_agent_surface_presets(first, surface, def, bt, cx),
        AgentSurfaceRowId::Header => render_agent_surface_choice(
            "agent-surface-header",
            first,
            "Header Style",
            "Floating Tern utility buttons, full standard studio top bar, or pure hidden chrome",
            AgentHeaderStyle::ALL,
            AgentHeaderStyle::label,
            surface.header_style,
            def.header_style,
            |cfg, value| cfg.header_style = value,
            bt,
            cx,
        ),
        AgentSurfaceRowId::TranscriptWidth => render_agent_surface_choice(
            "agent-surface-width",
            first,
            "Transcript Width",
            "Reading column width shared by both the transcript and composer dock",
            AgentTranscriptWidth::ALL,
            |width| match width {
                AgentTranscriptWidth::Narrow => "Narrow",
                AgentTranscriptWidth::Balanced => "Balanced",
                AgentTranscriptWidth::Wide => "Wide",
                AgentTranscriptWidth::Full => "Full",
            },
            surface.transcript_width,
            def.transcript_width,
            |cfg, value| cfg.transcript_width = value,
            bt,
            cx,
        ),
        AgentSurfaceRowId::ModelPicker => render_agent_surface_choice(
            "agent-surface-model-picker",
            first,
            "Model Picker Style",
            "Popover above the model selector or a centered dialog",
            AgentModelPickerStyle::ALL,
            AgentModelPickerStyle::label,
            surface.model_picker_style,
            def.model_picker_style,
            |cfg, value| cfg.model_picker_style = value,
            bt,
            cx,
        ),
        AgentSurfaceRowId::ToolDisplay => render_agent_surface_choice(
            "agent-surface-tools",
            first,
            "Tool Display",
            "How file reads, bash cards, edits, and subagents appear in the transcript",
            AgentToolDisplayMode::ALL,
            AgentToolDisplayMode::label,
            surface.tool_display_mode,
            def.tool_display_mode,
            |cfg, value| cfg.tool_display_mode = value,
            bt,
            cx,
        ),
        AgentSurfaceRowId::DiffStyle => render_agent_surface_choice(
            "agent-surface-diff",
            first,
            "Diff Style",
            "Inline unified word-diff, side-by-side split view, or compact change-only preview",
            AgentDiffStyle::ALL,
            AgentDiffStyle::label,
            surface.diff_style,
            def.diff_style,
            |cfg, value| cfg.diff_style = value,
            bt,
            cx,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_agent_surface_choice<T: Copy + Eq + 'static>(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    options: &'static [T],
    label: fn(&T) -> &'static str,
    current: T,
    default: T,
    set: fn(&mut AgentSurfaceConfig, T),
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected = options.iter().position(|value| *value == current).unwrap_or(0);
    tern_row(
        id,
        first,
        title,
        description,
        current != default,
        Some(cx.listener(move |this, _, _, cx| {
            mutate_agent_surface_setting(this, |cfg| set(cfg, default), cx);
            cx.stop_propagation();
        })),
        tern_segmented(
            id,
            options.iter().map(label),
            selected,
            cx.listener(move |this, &index, _, cx| {
                mutate_agent_surface_setting(this, |cfg| set(cfg, options[index]), cx);
            }),
            bt,
        ),
        bt,
    )
}

fn render_agent_surface_presets(
    first: bool,
    surface: &AgentSurfaceConfig,
    def: &AgentSurfaceConfig,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let active_preset = surface.matching_preset().or(surface.preset);
    let surface_is_default = surface == def;
    let hover_bg = bt.surface_raised_hover;

    let preset_cards: Vec<AnyElement> = AgentSurfacePreset::ALL
        .iter()
        .enumerate()
        .map(|(idx, &preset)| {
            let is_active = active_preset == Some(preset);
            div()
                .id(SharedString::from(format!("studio-agent-preset-{idx}")))
                .flex_1()
                .min_w(px(140.0))
                .p(px(10.0))
                .rounded(px(9.0))
                .border_1()
                .cursor_pointer()
                .when(is_active, |el| {
                    el.bg(bt.accent.opacity(0.14))
                        .border_color(bt.accent.opacity(0.55))
                })
                .when(!is_active, |el| {
                    el.bg(bt.surface_raised.opacity(0.65))
                        .border_color(bt.border_faint)
                        .hover(move |s| s.bg(hover_bg))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    mutate_agent_surface_setting(
                        this,
                        move |cfg| cfg.apply_preset(preset),
                        cx,
                    );
                    cx.stop_propagation();
                }))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if is_active { bt.text } else { bt.text_muted })
                                .truncate()
                                .child(preset.label()),
                        )
                        .when(is_active, |el| {
                            el.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(bt.accent),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(14.5))
                        .text_color(bt.text_faint)
                        .child(preset.description()),
                )
                .into_any_element()
        })
        .collect();

    tern_stacked_row(
        "agent-surface-presets",
        first,
        "Surface Presets",
        "1-click visual profiles applied live across all open Agent panes (or run /customize inside any pane)",
        !surface_is_default,
        Some(cx.listener(|this, _, _, cx| {
            mutate_agent_surface_setting(
                this,
                |cfg| cfg.apply_preset(AgentSurfacePreset::TernMinimal),
                cx,
            );
            cx.stop_propagation();
        })),
        Some(
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(bt.accent.opacity(0.12))
                .border_1()
                .border_color(bt.accent.opacity(0.28))
                .font_family(bt.font_mono.clone())
                .text_size(px(10.5))
                .text_color(bt.accent)
                .child(active_preset.map(|p| p.label()).unwrap_or("Custom"))
                .into_any_element(),
        ),
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .children(preset_cards)
            .into_any_element(),
        bt,
    )
}

fn agent_config_glyph(kind: AgentConfigKind) -> &'static [u8] {
    match kind {
        AgentConfigKind::PiSettings => glyph::Pi,
        AgentConfigKind::OmpConfig => glyph::Bot,
        AgentConfigKind::ClaudeSettings => glyph::Settings,
        AgentConfigKind::Instructions => glyph::BookOpen,
        AgentConfigKind::McpConfig => glyph::Server,
    }
}

fn render_discovered_agent_config_row(
    entry: &DiscoveredAgentConfig,
    idx: usize,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let first = idx == 0;
    let path_display = entry.path.display().to_string();
    let copy_path = path_display.clone();
    let open_path = entry.path.clone();
    let scope_key = match entry.scope {
        AgentConfigScope::Project => "project",
        AgentConfigScope::Global => "global",
    };
    let scope_badge = match entry.scope {
        AgentConfigScope::Project => bt.badge_active("Project"),
        AgentConfigScope::Global => bt.badge("Global"),
    };
    let dot_color = if entry.exists {
        bt.success
    } else {
        bt.text_faint
    };

    bt.card_row(first)
        .items_start()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(div().pt(px(2.0)).child(bt.row_icon(agent_config_glyph(entry.kind))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(status_dot(dot_color))
                                .child(bt.row_title(entry.label.clone()))
                                .child(scope_badge),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(if entry.exists {
                                    bt.text_muted
                                } else {
                                    bt.text_faint
                                })
                                .truncate()
                                .child(entry.summary.clone()),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_faint)
                                .truncate()
                                .child(path_display.clone()),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(entry.exists, |el| {
                    el.child(
                        bt.button("Open", ButtonStyle::Secondary, None)
                            .id(SharedString::from(format!(
                                "agent-cfg-open-{idx}-{scope_key}-{path_display}"
                            )))
                            .h(px(24.0))
                            .px(px(8.0))
                            .flex_row_reverse()
                            .gap(px(4.0))
                            .text_style(TextStyle::Caption)
                            .child(
                                bicons::icon(glyph::FileCode)
                                    .size(px(11.5))
                                    .text_color(bt.text_muted),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_overlay(window, cx);
                                this.open_file_in_code_editor(open_path.clone(), None, window, cx);
                                cx.stop_propagation();
                            })),
                    )
                })
                .child(
                    bt.ghost(SharedString::from(format!(
                        "agent-cfg-copy-{idx}-{scope_key}-{path_display}"
                    )))
                        .h(px(24.0))
                        .px(px(7.0))
                        .gap(px(4.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .tooltip(|window, cx| Tooltip::text("Copy config path", window, cx))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::Copy)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .child("Copy Path"),
                ),
        )
        .into_any_element()
}

// =============================================================================
// Page 3: Extensions
// =============================================================================

// =============================================================================
// Page 3: MCP Servers & Skills (Actionable Open + Copy Path + Uncapped Search)
// =============================================================================

fn render_mcp_and_skills_page(
    workspace: &WorkspaceView,
    filter: Option<&str>,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let project_root = workspace
        .model
        .active_space()
        .map(|s| s.root_dir.clone());

    let mcp_servers: Vec<&McpServerEntry> = match filter {
        Some(q) => matching_mcp_servers(&workspace.settings_mcp_servers, q),
        None => workspace.settings_mcp_servers.iter().collect(),
    };
    let skills: Vec<&SkillEntry> = match filter {
        Some(q) => matching_skills(&workspace.settings_skills, q),
        None => workspace.settings_skills.iter().collect(),
    };

    let has_mcp = !mcp_servers.is_empty();
    let mcp_rows: Vec<AnyElement> = mcp_servers
        .iter()
        .enumerate()
        .map(|(idx, server)| {
            render_mcp_server_row(server, idx == 0, project_root.as_deref(), bt, cx)
        })
        .collect();

    let total_skills = skills.len();
    let skill_rows: Vec<AnyElement> = skills
        .iter()
        .enumerate()
        .map(|(idx, skill)| render_skill_row(skill, idx == 0, bt, cx))
        .collect();
    let has_skills = !skill_rows.is_empty();

    let mcp_count_label = if workspace.settings_mcp_loading {
        "Scanning…".to_string()
    } else if mcp_servers.len() == 1 {
        "1 server".to_string()
    } else {
        format!("{} servers", mcp_servers.len())
    };
    let skills_count_label = if total_skills == 1 {
        "1 skill".to_string()
    } else {
        format!("{total_skills} skills")
    };

    let mcp_diag_summary = format_mcp_skills_diagnostics(
        &workspace.settings_mcp_servers,
        &workspace.settings_skills,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        // MCP Servers Section
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(bt.field_label("MCP Servers"))
                                .child(if has_mcp {
                                    bt.badge_active(mcp_count_label)
                                } else {
                                    bt.badge(mcp_count_label)
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bt.ghost("settings-copy-mcp-diagnostics")
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .gap(px(4.0))
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .tooltip(|window, cx| {
                                            Tooltip::text(
                                                "Copy MCP & Skills discovery diagnostics",
                                                window,
                                                cx,
                                            )
                                        })
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                mcp_diag_summary.clone(),
                                            ));
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            bicons::icon(glyph::Copy)
                                                .size(px(11.5))
                                                .text_color(bt.text_muted),
                                        )
                                        .child("Copy Diagnostics"),
                                )
                                .child(
                                    bt.button("Refresh", ButtonStyle::Secondary, None)
                                        .id("settings-refresh-mcp-skills")
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .flex_row_reverse()
                                        .gap(px(5.0))
                                        .text_style(TextStyle::Caption)
                                        .child(
                                            bicons::icon(glyph::RefreshCw)
                                                .size(px(12.0))
                                                .text_color(bt.text_muted),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_mcp_and_skills(cx);
                                            cx.stop_propagation();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(
                            "Discovered from <project>/.mcp.json, ~/.claude.json & Claude Desktop config",
                        ),
                )
                .when(has_mcp, |el| el.child(bt.group_box().children(mcp_rows)))
                .when(!has_mcp, |el| {
                    el.child(bt.group_box().child(bt.empty_state(
                        glyph::Server,
                        "No MCP servers configured",
                        "Define Model Context Protocol servers in .mcp.json or ~/.claude.json to expose tools to coding agents.",
                    )))
                }),
        )
        // Installed Skills Section
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(bt.field_label("Installed Skills (SKILL.md)"))
                                .child(if has_skills {
                                    bt.badge_active(skills_count_label)
                                } else {
                                    bt.badge(skills_count_label)
                                }),
                        )
                        .when(total_skills > DEFAULT_VISIBLE_SKILLS_CAP && filter.is_none(), |el| {
                            el.child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .child("Use Search above to filter all skills"),
                            )
                        }),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(
                            "Scanned from .agents/skills, .claude/skills, ~/.agents/skills & ~/.claude/skills",
                        ),
                )
                .when(has_skills, |el| {
                    el.child(ExpandableSkillList {
                        id: SharedString::from("settings-skills-list"),
                        rows: skill_rows,
                        cap: if filter.is_some() {
                            usize::MAX
                        } else {
                            DEFAULT_VISIBLE_SKILLS_CAP
                        },
                    })
                })
                .when(!has_skills, |el| {
                    el.child(bt.group_box().child(bt.empty_state(
                        glyph::Wrench,
                        "No SKILL.md skills discovered",
                        "Add reusable agent workflows under .agents/skills/<name>/SKILL.md or ~/.claude/skills/<name>/SKILL.md.",
                    )))
                }),
        )
        .into_any_element()
}

fn render_mcp_server_row(
    server: &McpServerEntry,
    first: bool,
    project_root: Option<&Path>,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let (transport_glyph, transport_label, endpoint_str) = match &server.transport {
        McpTransport::Stdio { command, args } => {
            let cmd = if args.is_empty() {
                command.clone()
            } else {
                format!("{command} {}", args.join(" "))
            };
            (glyph::Server, "Stdio", cmd)
        }
        McpTransport::Http { url } => (glyph::Globe, "HTTP", url.clone()),
    };

    let home_dir = dirs::home_dir();
    let resolved_path =
        resolve_mcp_source_path(&server.source, project_root, home_dir.as_deref());
    let copy_target = resolved_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| server.source.clone());

    bt.card_row(first)
        .items_start()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(div().pt(px(2.0)).child(bt.row_icon(transport_glyph)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(bt.row_title(server.name.clone()))
                                .child(match server.scope {
                                    ConfigScope::Project => bt.badge_active(server.scope.label()),
                                    ConfigScope::User => bt.badge(server.scope.label()),
                                })
                                .child(bt.badge(transport_label))
                                .when(!server.enabled, |el| el.child(bt.badge("Disabled"))),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.surface)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(bt.font_mono.clone())
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(endpoint_str),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_faint)
                                .truncate()
                                .child(server.source.clone()),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(resolved_path, |el, path| {
                    let open_id = SharedString::from(format!(
                        "mcp-open-{}-{}",
                        server.scope.label(),
                        server.name
                    ));
                    el.child(
                        bt.button("Open", ButtonStyle::Secondary, None)
                            .id(open_id)
                            .h(px(24.0))
                            .px(px(8.0))
                            .flex_row_reverse()
                            .gap(px(4.0))
                            .text_style(TextStyle::Caption)
                            .child(
                                bicons::icon(glyph::FileCode)
                                    .size(px(11.5))
                                    .text_color(bt.text_muted),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_overlay(window, cx);
                                this.open_file_in_code_editor(path.clone(), None, window, cx);
                                cx.stop_propagation();
                            })),
                    )
                })
                .child(
                    bt.ghost(SharedString::from(format!(
                        "mcp-copy-{}-{}",
                        server.scope.label(),
                        server.name
                    )))
                    .h(px(24.0))
                    .px(px(7.0))
                    .gap(px(4.0))
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_muted)
                    .tooltip(|window, cx| Tooltip::text("Copy config path", window, cx))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_target.clone()));
                        cx.stop_propagation();
                    })
                    .child(
                        bicons::icon(glyph::Copy)
                            .size(px(11.5))
                            .text_color(bt.text_muted),
                    )
                    .child("Copy Path"),
                ),
        )
        .into_any_element()
}

fn render_skill_row(
    skill: &SkillEntry,
    first: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let description_preview = truncate_chars(skill.description.trim(), SKILL_DESC_MAX_CHARS);
    let skill_path = skill.path.clone();
    let copy_path = skill.path.display().to_string();

    bt.card_row(first)
        .items_start()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(div().pt(px(2.0)).child(bt.row_icon(glyph::Wrench)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(bt.row_title(skill.name.clone()))
                                .child(match skill.scope {
                                    ConfigScope::Project => bt.badge_active(skill.scope.label()),
                                    ConfigScope::User => bt.badge(skill.scope.label()),
                                }),
                        )
                        .when(!description_preview.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_style(TextStyle::Callout)
                                    .text_color(bt.text_muted)
                                    .child(description_preview),
                            )
                        })
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_faint)
                                .truncate()
                                .child(skill.source_dir.clone()),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    bt.button("Open", ButtonStyle::Secondary, None)
                        .id(SharedString::from(format!(
                            "skill-open-{}-{}",
                            skill.scope.label(),
                            skill.name
                        )))
                        .h(px(24.0))
                        .px(px(8.0))
                        .flex_row_reverse()
                        .gap(px(4.0))
                        .text_style(TextStyle::Caption)
                        .child(
                            bicons::icon(glyph::BookOpen)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_overlay(window, cx);
                            this.open_file_in_code_editor(skill_path.clone(), None, window, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    bt.ghost(SharedString::from(format!(
                        "skill-copy-{}-{}",
                        skill.scope.label(),
                        skill.name
                    )))
                    .h(px(24.0))
                    .px(px(7.0))
                    .gap(px(4.0))
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_muted)
                    .tooltip(|window, cx| Tooltip::text("Copy SKILL.md path", window, cx))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                        cx.stop_propagation();
                    })
                    .child(
                        bicons::icon(glyph::Copy)
                            .size(px(11.5))
                            .text_color(bt.text_muted),
                    )
                    .child("Copy Path"),
                ),
        )
        .into_any_element()
}

// =============================================================================
fn render_files_and_editor_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let explorer_section = tern_section(
        "File Explorer",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::FilesHiddenDefault,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::FilesHidden,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorAutoHideTree,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    let editor_section = tern_section(
        "Code Editor",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorFontSize,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorTabSize,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorInsertSpaces,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorWordWrap,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorLineNumbers,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorTrimTrailingWhitespace,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::EditorInsertFinalNewline,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    let search_section = tern_section(
        "Project Search",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::SearchCaseSensitive,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::SearchRespectGitignore,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    let (agent_file_sections, _) =
        workspace.render_emu_sections(PiSettingsCategory::Files, "", cx);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(explorer_section)
        .child(editor_section)
        .child(search_section)
        .children(agent_file_sections)
        .into_any_element()
}

fn render_git_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let mut scm_rows = vec![
        render_setting_row_by_id(
            workspace,
            SettingRowId::CollapseUntracked,
            true,
            settings,
            defaults,
            bt,
            window,
            cx,
        ),
        render_setting_row_by_id(
            workspace,
            SettingRowId::GitAutoRefresh,
            false,
            settings,
            defaults,
            bt,
            window,
            cx,
        ),
        render_setting_row_by_id(
            workspace,
            SettingRowId::GitConfirmDestructive,
            false,
            settings,
            defaults,
            bt,
            window,
            cx,
        ),
    ];
    if let Some(override_row) = active_override_row(workspace, SettingsCategory::Git, settings, bt, cx) {
        scm_rows.push(override_row);
    }

    let scm_section = tern_section("Source Control & Worktrees", scm_rows, bt);

    let diff_section = tern_section(
        "Diff Viewer",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::DiffDefaultSplit,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::DiffRail,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::DiffWordLevel,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::DiffIgnoreWhitespace,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_setting_row_by_id(
                workspace,
                SettingRowId::DiffContextLines,
                false,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
        ],
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(scm_section)
        .child(diff_section)
        .into_any_element()
}

fn render_plugins_and_mcp_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let mcp_and_skills = render_mcp_and_skills_page(workspace, None, bt, cx);
    let bundled_extensions = tern_section(
        "Bundled Agent Extensions",
        render_emu_bundled_extension_rows(settings, bt, cx),
        bt,
    );
    let (installed_plugins, _) =
        workspace.render_emu_sections(PiSettingsCategory::InstalledPlugins, "", cx);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(mcp_and_skills)
        .child(bundled_extensions)
        .children(installed_plugins)
        .into_any_element()
}

fn render_sessions_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let discovery = &workspace.discovered_agent_configs;
    let count_label = if workspace.settings_agent_configs_loading {
        "Scanning…".to_string()
    } else {
        let existing = discovery.entries.iter().filter(|e| e.exists).count();
        format!("{existing} found")
    };
    let mut config_list_rows: Vec<AnyElement> = discovery
        .entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| render_discovered_agent_config_row(entry, idx, bt, cx))
        .collect();
    if config_list_rows.is_empty() {
        config_list_rows.push(
            div()
                .px(px(12.0))
                .py(px(14.0))
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child("No agent config files scanned yet. Click Refresh to inspect.")
                .into_any_element(),
        );
    }

    let discovered_configs_row = tern_stacked_row(
        "sessions-discovered-configs",
        false,
        "Discovered Agent Configs",
        format!(
            "{count_label} · ~/.omp/agent/config.yml, ~/.pi/agent/settings.json, ~/.claude, CLAUDE.md, AGENTS.md"
        ),
        false,
        None::<fn(&gpui::ClickEvent, &mut Window, &mut App)>,
        Some(
            bt.button("Refresh", ButtonStyle::Ghost, None)
                .id("sessions-refresh-agent-configs")
                .h(px(26.0))
                .px(px(8.0))
                .flex_row_reverse()
                .gap(px(5.0))
                .text_style(TextStyle::Caption)
                .child(
                    bicons::icon(glyph::RefreshCw)
                        .size(px(12.0))
                        .text_color(bt.text_muted),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_agent_configs(cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
        ),
        div()
            .w_full()
            .rounded(px(9.0))
            .bg(bt.surface_raised.opacity(0.4))
            .border_1()
            .border_color(bt.border_faint)
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(config_list_rows)
            .into_any_element(),
        bt,
    );

    let session_section = tern_section(
        "Workspace Sessions",
        vec![
            render_setting_row_by_id(
                workspace,
                SettingRowId::RestoreSessionOnLaunch,
                true,
                settings,
                defaults,
                bt,
                window,
                cx,
            ),
            render_session_storage_row(false, bt, cx),
        ],
        bt,
    );

    let sync_section = tern_section(
        "Agent Config Sync",
        vec![
            render_pi_sync_json_row(workspace, true, settings, defaults, bt, cx),
            discovered_configs_row,
        ],
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(session_section)
        .child(sync_section)
        .into_any_element()
}

fn render_diagnostics_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let detected = detect_available_backends_with_config(&settings.agent_config);
    let runtime_rows: Vec<AnyElement> = detected
        .iter()
        .enumerate()
        .map(|(idx, d)| {
            let installed = d.is_installed();
            let path_text = d
                .binary_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| format!("`{}` not found in PATH", d.backend.binary_name()));
            let badge = if installed && d.acp_available {
                "CLI · ACP"
            } else if installed {
                "CLI"
            } else {
                "missing"
            };
            bt.card_row(idx == 0)
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(status_dot(if installed {
                            bt.success
                        } else {
                            bt.text_faint.opacity(0.4)
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .child(d.backend.display_name()),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .truncate()
                                        .child(path_text),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(if installed { bt.accent } else { bt.text_faint })
                        .child(badge),
                )
                .into_any_element()
        })
        .collect();

    let runtimes_section = tern_section("Detected Coding Agent Runtimes", runtime_rows, bt);
    let shell_section = tern_section(
        "Shell & Activity",
        vec![
            render_default_shell_row(workspace, true, settings, bt, window, cx),
            render_idle_timeout_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );
    let diag_section = tern_section(
        "Workspace Diagnostics & Processes",
        vec![render_diagnostics_row(workspace, true, bt, cx)],
        bt,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(runtimes_section)
        .child(diag_section)
        .child(shell_section)
        .into_any_element()
}

// =============================================================================
// Page 5: Terminal (Typography, Cursor, Scrolling, Programs, Prompt & Shell)
// =============================================================================

fn render_terminal_input_page(
    workspace: &WorkspaceView,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let typography_section = tern_section(
        "Typography & Cursor",
        vec![
            render_font_family_row(true, settings, defaults, bt, cx),
            render_font_size_row(false, settings, defaults, bt, cx),
            render_line_height_row(false, settings, defaults, bt, cx),
            render_bold_is_bright_row(false, settings, defaults, bt, cx),
            render_cursor_shape_row(false, settings, defaults, bt, cx),
            render_cursor_blink_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let prompt_section = tern_section(
        "Prompt",
        vec![
            render_native_prompt_row(true, settings, defaults, bt, cx),
            render_prompt_preset_row(false, settings, bt, cx),
            render_prompt_custom_glyph_row(workspace, false, settings, defaults, bt, window, cx),
            render_prompt_colors_row(false, settings, bt, cx),
            render_prompt_fill_row(false, settings, bt, cx),
            render_prompt_shape_row(false, settings, bt, cx),
            render_prompt_frame_row(false, settings, bt, cx),
            render_prompt_separators_row(false, settings, bt, cx),
            render_prompt_git_style_row(false, settings, bt, cx),
            render_prompt_directory_style_row(false, settings, bt, cx),
            render_prompt_icons_row(false, settings, bt, cx),
            render_prompt_clock_style_row(false, settings, bt, cx),
            render_prompt_blank_line_row(false, settings, defaults, bt, cx),
            render_prompt_segments_row(false, settings, bt, cx),
        ],
        bt,
    );

    let scrolling_section = tern_section(
        "Scrolling",
        vec![
            render_smooth_scrolling_row(true, settings, defaults, bt, cx),
            render_elastic_overscroll_row(false, settings, defaults, bt, cx),
            render_scrollbar_visibility_row(false, settings, defaults, bt, cx),
            render_three_finger_swipes_row(false, settings, defaults, bt, cx),
            render_scroll_multiplier_row(false, settings, defaults, bt, cx),
            render_scrollback_row(false, settings, defaults, bt, cx),
            render_scroll_on_input_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let programs_section = tern_section(
        "Programs",
        vec![
            render_terminal_ide_composer_row(true, settings, defaults, bt, cx),
            render_native_program_surfaces_row(false, settings, defaults, bt, cx),
            render_native_command_output_row(false, settings, defaults, bt, cx),
            render_fold_output_longer_than_row(false, settings, defaults, bt, cx),
            render_native_completion_row(false, settings, defaults, bt, cx),
            render_native_composer_editing_row(false, settings, defaults, bt, cx),
            render_autocorrect_in_chat_row(false, settings, defaults, bt, cx),
        ],
        bt,
    );

    let layout_shell_section = tern_section(
        "Layout, Input & Shell",
        vec![
            render_terminal_padding_preview_row(true, settings, bt),
            render_pane_padding_stepper_row(false, settings, defaults, bt, cx),
            render_pane_padding_y_stepper_row(false, settings, defaults, bt, cx),
            render_pane_margin_stepper_row(false, settings, defaults, bt, cx),
            render_option_as_meta_row(false, settings, defaults, bt, cx),
            render_bell_behavior_row(false, settings, defaults, bt, cx),
            render_close_on_exit_row(false, settings, defaults, bt, cx),
            render_setting_row_by_id(workspace, SettingRowId::ConfirmPaste, false, settings, defaults, bt, window, cx),
            render_copy_on_select_row(false, settings, defaults, bt, cx),
            render_trim_whitespace_row(false, settings, defaults, bt, cx),
            render_semantic_chars_row(workspace, false, settings, defaults, bt, window, cx),
            render_default_shell_row(workspace, false, settings, bt, window, cx),
        ],
        bt,
    );

    let (agent_shell_sections, _) =
        workspace.render_emu_sections(PiSettingsCategory::Shell, "", cx);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(render_live_preview_card(settings, bt))
        .child(typography_section)
        .child(scrolling_section)
        .child(programs_section)
        .child(prompt_section)
        .child(layout_shell_section)
        .children(agent_shell_sections)
        .into_any_element()
}

// =============================================================================
// Page 7: Shortcuts (Bezel Table + popover::kbd_hint)
// =============================================================================

fn render_shortcuts_table(docs: &[&KeybindingDoc], bt: &BezelTheme) -> AnyElement {
    let columns = [
        Column::new("Action", Width::Flex(1.0)),
        Column::new("Group", Width::Fixed(px(150.0))),
        Column::new("Shortcut", Width::Fixed(px(130.0))).align_end(),
    ];

    table::table(bt)
        .child(
            table::header(bt)
                .children(columns.iter().map(|col| table::header_cell(bt, col, None))),
        )
        .children(docs.iter().enumerate().map(|(idx, doc)| {
            table::row(
                bt,
                &columns,
                idx == 0,
                Selection::None,
                vec![
                    div()
                        .text_style(TextStyle::Body)
                        .text_color(bt.text)
                        .truncate()
                        .child(doc.label)
                        .into_any_element(),
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(doc.group)
                        .into_any_element(),
                    div()
                        .w_full()
                        .flex()
                        .justify_end()
                        .child(popover::kbd_hint(bt, doc.shortcut))
                        .into_any_element(),
                ],
            )
        }))
        .into_any_element()
}

// =============================================================================
// Individual Setting Row Dispatch & Implementations
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn render_setting_row_by_id(
    workspace: &WorkspaceView,
    row_id: SettingRowId,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    match row_id {
        SettingRowId::ColorBrightness => color_adjustment_slider_row(
            "color-brightness",
            first,
            "Brightness",
            glyph::Sparkles,
            settings.color_adjustments.brightness,
            SLIDER_COLOR_BRIGHTNESS,
            format!("{:+.0}%", settings.color_adjustments.brightness * 100.0).replace("+0%", "0%"),
            settings.color_adjustments.brightness.abs() > 0.001,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.brightness = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.brightness = 0.0, cx);
            },
        ),
        SettingRowId::ColorContrast => color_adjustment_slider_row(
            "color-contrast",
            first,
            "Contrast",
            glyph::SlidersHorizontal,
            settings.color_adjustments.contrast,
            SLIDER_COLOR_CONTRAST,
            format!("{:+.0}%", settings.color_adjustments.contrast * 100.0).replace("+0%", "0%"),
            settings.color_adjustments.contrast.abs() > 0.001,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.contrast = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.contrast = 0.0, cx);
            },
        ),
        SettingRowId::ColorGamma => color_adjustment_slider_row(
            "color-gamma",
            first,
            "Gamma",
            glyph::ChartColumn,
            settings.color_adjustments.gamma,
            SLIDER_COLOR_GAMMA,
            format!("{:.2}", settings.color_adjustments.gamma),
            (settings.color_adjustments.gamma - 1.0).abs() > 0.005,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.gamma = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.gamma = 1.0, cx);
            },
        ),
        SettingRowId::ColorSaturation => color_adjustment_slider_row(
            "color-saturation",
            first,
            "Saturation",
            glyph::Palette,
            settings.color_adjustments.saturation,
            SLIDER_COLOR_SATURATION,
            format!("{:+.0}%", settings.color_adjustments.saturation * 100.0).replace("+0%", "0%"),
            settings.color_adjustments.saturation.abs() > 0.001,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.saturation = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.saturation = 0.0, cx);
            },
        ),
        SettingRowId::ColorVibrance => color_adjustment_slider_row(
            "color-vibrance",
            first,
            "Vibrance",
            glyph::Sparkles,
            settings.color_adjustments.vibrance,
            SLIDER_COLOR_VIBRANCE,
            format!("{:+.0}%", settings.color_adjustments.vibrance * 100.0).replace("+0%", "0%"),
            settings.color_adjustments.vibrance.abs() > 0.001,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.vibrance = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.vibrance = 0.0, cx);
            },
        ),
        SettingRowId::ColorWarmth => color_adjustment_slider_row(
            "color-warmth",
            first,
            "Warmth",
            glyph::Flame,
            settings.color_adjustments.warmth,
            SLIDER_COLOR_WARMTH,
            format!("{:+.0}%", settings.color_adjustments.warmth * 100.0).replace("+0%", "0%"),
            settings.color_adjustments.warmth.abs() > 0.001,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.color_adjustments.warmth = val, cx);
            },
            |this, cx| {
                this.mutate_settings(|s| s.color_adjustments.warmth = 0.0, cx);
            },
        ),
        SettingRowId::WindowMaterial => segmented_card_row(
            "window-material",
            first,
            "Material",
            "What the window's surfaces are made of.",
            settings.window_material != defaults.window_material,
            ["Liquid Glass", "Clear", "Solid"],
            match settings.window_material {
                WindowMaterial::LiquidGlass => 0,
                WindowMaterial::Clear => 1,
                WindowMaterial::Solid => 2,
            },
            bt,
            cx.listener(|this, ix: &usize, _, cx| {
                let mat = match *ix {
                    0 => WindowMaterial::LiquidGlass,
                    2 => WindowMaterial::Solid,
                    _ => WindowMaterial::Clear,
                };
                this.mutate_settings(|s| s.window_material = mat, cx);
            }),
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(
                    |s| s.window_material = AppSettings::default().window_material,
                    cx,
                );
                cx.stop_propagation();
            })),
        ),
        SettingRowId::OverarchingTheme => render_overarching_theme_selector(settings, bt, cx),
        SettingRowId::AppearanceMode => {
            render_appearance_mode_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AccentColor => render_accent_color_row(first, settings, defaults, bt, cx),
        SettingRowId::UiDensity => render_ui_density_row(first, settings, defaults, bt, cx),
        SettingRowId::AppZoom => render_app_zoom_row(first, settings, defaults, bt, cx),
        SettingRowId::ChromeContrast => {
            render_chrome_contrast_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::FloatingCards => {
            render_floating_cards_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::WindowOpacity => {
            render_window_opacity_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::PaneOpacity => render_pane_opacity_row(first, settings, defaults, bt, cx),
        SettingRowId::UnfocusedPaneOpacity => {
            render_unfocused_opacity_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::PaneRadius => render_pane_radius_row(first, settings, defaults, bt, cx),
        SettingRowId::PanePadding => render_pane_padding_row(first, settings, defaults, bt, cx),
        SettingRowId::PanePaddingY => render_pane_padding_y_row(first, settings, defaults, bt, cx),
        SettingRowId::PaneMargin => render_pane_margin_row(first, settings, defaults, bt, cx),
        SettingRowId::ContrastLevel => {
            render_contrast_level_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::M3Themes => render_m3_themes_row(first, settings, bt, cx),
        SettingRowId::M3SeedHex => render_m3_seed_row(workspace, first, settings, bt, window, cx),
        SettingRowId::AgentDefaultBackend => {
            render_agent_default_backend_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentProtocolMode => {
            render_agent_protocol_mode_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentPermissionMode => {
            render_agent_permission_mode_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentCustomPiBinary => {
            render_agent_pi_binary_row(workspace, first, settings, defaults, bt, window, cx)
        }
        SettingRowId::AgentCustomOmpBinary => {
            render_agent_omp_binary_row(workspace, first, settings, defaults, bt, window, cx)
        }
        SettingRowId::AgentExtraCliFlags => {
            render_agent_extra_flags_row(workspace, first, settings, defaults, bt, window, cx)
        }
        SettingRowId::PiSyncJson => {
            render_pi_sync_json_row(workspace, first, settings, defaults, bt, cx)
        }
        SettingRowId::EmuBundledExtensions => {
            render_emu_bundled_extensions_search_row(first, settings, bt, cx)
        }
        SettingRowId::AgentSurface(row) => {
            render_agent_surface_row(row, first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentAutoFoldTools => {
            render_agent_auto_fold_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentInlineToolDiffs => {
            render_agent_inline_diffs_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentThinkingVisibility => {
            render_agent_thinking_visibility_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentShowPlanWidget => {
            render_agent_show_plan_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentShowContextHud => {
            render_agent_show_context_hud_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentShowTokenCost => {
            render_agent_show_token_cost_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentShowAvatarsAndOrb => {
            render_agent_show_avatars_orb_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AgentCompactTranscript => {
            render_agent_compact_transcript_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::FilesHiddenDefault => render_app_toggle(
            "files-hidden-default",
            first,
            "Show hidden files by default",
            "Always show dotfiles in File Explorer and Code Editor across all projects.",
            settings.files_show_hidden_default,
            defaults.files_show_hidden_default,
            |s| &mut s.files_show_hidden_default,
            bt,
            cx,
        ),
        SettingRowId::FilesHidden => {
            let root = workspace
                .model
                .active_space()
                .map(|s| s.root_dir.clone())
                .unwrap_or_else(|| workspace.model.focused_pane_cwd());
            let show = settings.show_hidden_roots.contains(&root);
            let reset_root = root.clone();
            toggle_card_row(
                "files-hidden",
                first,
                "Show hidden files",
                "Include dotfiles in Files and the editor for the active project.",
                show,
                show,
                bt,
                cx.listener(move |this, _, _, cx| {
                    this.set_hidden_files(&root, !show, cx);
                    cx.stop_propagation();
                }),
                Some(cx.listener(move |this, _, _, cx| {
                    this.set_hidden_files(&reset_root, false, cx);
                    cx.stop_propagation();
                })),
            )
        }
        SettingRowId::EditorFontSize => slider_card_row(
            "editor-font-size",
            first,
            "Editor Font Size",
            "Monospace text size used in the Code Editor and previews.",
            settings.editor_font_size,
            SLIDER_EDITOR_FONT_SIZE,
            format!("{:.1} px", settings.editor_font_size),
            (settings.editor_font_size - defaults.editor_font_size).abs() > 0.05,
            bt,
            cx,
            |this, val, cx| {
                this.mutate_settings(|s| s.editor_font_size = val, cx);
            },
            |this, cx| {
                this.mutate_settings(
                    |s| s.editor_font_size = AppSettings::default().editor_font_size,
                    cx,
                );
            },
        ),
        SettingRowId::EditorTabSize => segmented_card_row(
            "editor-tab-size",
            first,
            "Tab Size",
            "Number of spaces per indentation level in Code Editor.",
            settings.editor_tab_size != defaults.editor_tab_size,
            ["2", "4", "8"],
            match settings.editor_tab_size {
                2 => 0,
                8 => 2,
                _ => 1,
            },
            bt,
            cx.listener(|this, ix: &usize, _, cx| {
                let sz = match *ix {
                    0 => 2,
                    2 => 8,
                    _ => 4,
                };
                this.mutate_settings(|s| s.editor_tab_size = sz, cx);
            }),
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(
                    |s| s.editor_tab_size = AppSettings::default().editor_tab_size,
                    cx,
                );
                cx.stop_propagation();
            })),
        ),
        SettingRowId::EditorInsertSpaces => render_app_toggle(
            "editor-insert-spaces",
            first,
            "Insert Spaces for Tab",
            "Insert spaces instead of literal tab characters when indenting.",
            settings.editor_insert_spaces,
            defaults.editor_insert_spaces,
            |s| &mut s.editor_insert_spaces,
            bt,
            cx,
        ),
        SettingRowId::EditorWordWrap => render_app_toggle(
            "editor-word-wrap",
            first,
            "Word Wrap",
            "Soft-wrap long lines inside the Code Editor viewport.",
            settings.editor_word_wrap,
            defaults.editor_word_wrap,
            |s| &mut s.editor_word_wrap,
            bt,
            cx,
        ),
        SettingRowId::EditorLineNumbers => render_app_toggle(
            "editor-line-numbers",
            first,
            "Show Line Numbers",
            "Display line number gutter alongside editable code buffers.",
            settings.editor_line_numbers,
            defaults.editor_line_numbers,
            |s| &mut s.editor_line_numbers,
            bt,
            cx,
        ),
        SettingRowId::EditorTrimTrailingWhitespace => render_app_toggle(
            "editor-trim-ws",
            first,
            "Trim Trailing Whitespace on Save",
            "Strip trailing spaces and tabs from every line when saving a file.",
            settings.editor_trim_trailing_whitespace,
            defaults.editor_trim_trailing_whitespace,
            |s| &mut s.editor_trim_trailing_whitespace,
            bt,
            cx,
        ),
        SettingRowId::EditorInsertFinalNewline => render_app_toggle(
            "editor-final-newline",
            first,
            "Insert Final Newline on Save",
            "Ensure non-empty files end with a newline when saved.",
            settings.editor_insert_final_newline,
            defaults.editor_insert_final_newline,
            |s| &mut s.editor_insert_final_newline,
            bt,
            cx,
        ),
        SettingRowId::EditorAutoHideTree => render_app_toggle(
            "editor-auto-hide-tree",
            first,
            "Auto-Hide Embedded File Tree",
            "Hide Code Editor's built-in tree when standalone File Explorer is open.",
            settings.editor_auto_hide_tree,
            defaults.editor_auto_hide_tree,
            |s| &mut s.editor_auto_hide_tree,
            bt,
            cx,
        ),
        SettingRowId::SearchCaseSensitive => render_app_toggle(
            "search-case-sensitive",
            first,
            "Case-Sensitive Search by Default",
            "Match exact letter casing in new Project Search queries.",
            settings.search_case_sensitive_default,
            defaults.search_case_sensitive_default,
            |s| &mut s.search_case_sensitive_default,
            bt,
            cx,
        ),
        SettingRowId::SearchRespectGitignore => render_app_toggle(
            "search-respect-gitignore",
            first,
            "Respect .gitignore in Search",
            "Skip files ignored by .gitignore during ripgrep Project Search.",
            settings.search_respect_gitignore,
            defaults.search_respect_gitignore,
            |s| &mut s.search_respect_gitignore,
            bt,
            cx,
        ),
        SettingRowId::GitAutoRefresh => render_app_toggle(
            "git-auto-refresh",
            first,
            "Auto-Refresh Git Status",
            "Automatically refresh changed files and branch stats when returning to the app.",
            settings.git_auto_refresh,
            defaults.git_auto_refresh,
            |s| &mut s.git_auto_refresh,
            bt,
            cx,
        ),
        SettingRowId::GitConfirmDestructive => render_app_toggle(
            "git-confirm-destructive",
            first,
            "Confirm Destructive Git Actions",
            "Prompt before discarding uncommitted edits or force-removing worktrees.",
            settings.git_confirm_destructive,
            defaults.git_confirm_destructive,
            |s| &mut s.git_confirm_destructive,
            bt,
            cx,
        ),
        SettingRowId::DiffDefaultSplit => segmented_card_row(
            "diff-default-split",
            first,
            "Default Diff Layout",
            "Choose whether new Git Diff views open in Unified or Side-by-Side mode.",
            settings.diff_default_split != defaults.diff_default_split,
            ["Unified", "Side-by-Side"],
            usize::from(settings.diff_default_split),
            bt,
            cx.listener(|this, ix: &usize, _, cx| {
                this.mutate_settings(|s| s.diff_default_split = *ix == 1, cx);
            }),
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(
                    |s| s.diff_default_split = AppSettings::default().diff_default_split,
                    cx,
                );
                cx.stop_propagation();
            })),
        ),
        SettingRowId::DiffWordLevel => render_app_toggle(
            "diff-word-level",
            first,
            "Word-Level Inline Diffs",
            "Highlight exact changed tokens inside modified lines.",
            settings.diff_word_level,
            defaults.diff_word_level,
            |s| &mut s.diff_word_level,
            bt,
            cx,
        ),
        SettingRowId::DiffIgnoreWhitespace => render_app_toggle(
            "diff-ignore-whitespace",
            first,
            "Ignore Whitespace in Diffs",
            "Hide indentation-only changes when reviewing diffs.",
            settings.diff_ignore_whitespace,
            defaults.diff_ignore_whitespace,
            |s| &mut s.diff_ignore_whitespace,
            bt,
            cx,
        ),
        SettingRowId::DiffContextLines => segmented_card_row(
            "diff-context-lines",
            first,
            "Diff Context Lines",
            "Number of unchanged surrounding lines shown around each diff hunk.",
            settings.diff_context_lines != defaults.diff_context_lines,
            ["3", "5", "10"],
            match settings.diff_context_lines {
                5 => 1,
                10 => 2,
                _ => 0,
            },
            bt,
            cx.listener(|this, ix: &usize, _, cx| {
                let lines = match *ix {
                    1 => 5,
                    2 => 10,
                    _ => 3,
                };
                this.mutate_settings(|s| s.diff_context_lines = lines, cx);
            }),
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(
                    |s| s.diff_context_lines = AppSettings::default().diff_context_lines,
                    cx,
                );
                cx.stop_propagation();
            })),
        ),
        SettingRowId::RestoreSessionOnLaunch => render_app_toggle(
            "restore-session-on-launch",
            first,
            "Restore Workspaces on Launch",
            "Reopen your previous workspaces, tabs, and split panes when starting TermEmu.",
            settings.restore_session_on_launch,
            defaults.restore_session_on_launch,
            |s| &mut s.restore_session_on_launch,
            bt,
            cx,
        ),
        SettingRowId::DiffRail => segmented_card_row(
            "diff-rail",
            first,
            "File rail",
            "Choose how new wide diffs open. Narrow diffs start with the rail hidden.",
            settings.diff_file_rail.is_some(),
            ["Auto", "Show", "Hide"],
            match settings.diff_file_rail {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            },
            bt,
            cx.listener(|this, index: &usize, _, cx| {
                this.mutate_settings(
                    |s| {
                        s.diff_file_rail = match index {
                            1 => Some(true),
                            2 => Some(false),
                            _ => None,
                        }
                    },
                    cx,
                );
            }),
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(|s| s.diff_file_rail = None, cx);
                cx.stop_propagation();
            })),
        ),
        SettingRowId::CollapseUntracked => render_app_toggle(
            "scm-collapse-untracked",
            first,
            "Collapse untracked files",
            "Collapse untracked files unless this repository has a saved choice.",
            settings.scm_collapse_untracked,
            defaults.scm_collapse_untracked,
            |s| &mut s.scm_collapse_untracked,
            bt,
            cx,
        ),
        SettingRowId::ConfirmPaste => render_app_toggle(
            "confirm-multiline-paste",
            first,
            "Ask before multiline paste",
            "Review multiline text before pasting when the shell lacks bracketed paste.",
            settings.confirm_multiline_paste,
            defaults.confirm_multiline_paste,
            |s| &mut s.confirm_multiline_paste,
            bt,
            cx,
        ),
        SettingRowId::FontFamily => render_font_family_row(first, settings, defaults, bt, cx),
        SettingRowId::FontSize => render_font_size_row(first, settings, defaults, bt, cx),
        SettingRowId::LineHeight => render_line_height_row(first, settings, defaults, bt, cx),
        SettingRowId::BoldIsBright => render_bold_is_bright_row(first, settings, defaults, bt, cx),
        SettingRowId::CursorShape => render_cursor_shape_row(first, settings, defaults, bt, cx),
        SettingRowId::CursorBlink => render_cursor_blink_row(first, settings, defaults, bt, cx),
        SettingRowId::SmoothScrolling => {
            render_smooth_scrolling_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::ElasticOverscroll => {
            render_elastic_overscroll_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::ScrollbarVisibility => {
            render_scrollbar_visibility_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::ThreeFingerSwipes => {
            render_three_finger_swipes_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::ScrollbackLines => render_scrollback_row(first, settings, defaults, bt, cx),
        SettingRowId::ScrollMultiplier => {
            render_scroll_multiplier_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::ScrollToBottomOnInput => {
            render_scroll_on_input_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::NativeProgramSurfaces => {
            render_native_program_surfaces_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::NativeCommandOutput => {
            render_native_command_output_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::FoldOutputLongerThan => {
            render_fold_output_longer_than_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::NativeCompletion => {
            render_native_completion_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::NativeComposerEditing => {
            render_native_composer_editing_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::TerminalIdeComposer => {
            render_terminal_ide_composer_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::AutocorrectInChat => {
            render_autocorrect_in_chat_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::NativePrompt => render_native_prompt_row(first, settings, defaults, bt, cx),
        SettingRowId::PromptPreset => render_prompt_preset_row(first, settings, bt, cx),
        SettingRowId::PromptCustomGlyph => {
            render_prompt_custom_glyph_row(workspace, first, settings, defaults, bt, window, cx)
        }
        SettingRowId::PromptColors => render_prompt_colors_row(first, settings, bt, cx),
        SettingRowId::PromptFill => render_prompt_fill_row(first, settings, bt, cx),
        SettingRowId::PromptShape => render_prompt_shape_row(first, settings, bt, cx),
        SettingRowId::PromptFrame => render_prompt_frame_row(first, settings, bt, cx),
        SettingRowId::PromptSeparators => render_prompt_separators_row(first, settings, bt, cx),
        SettingRowId::PromptGitStyle => render_prompt_git_style_row(first, settings, bt, cx),
        SettingRowId::PromptDirectoryStyle => {
            render_prompt_directory_style_row(first, settings, bt, cx)
        }
        SettingRowId::PromptIcons => render_prompt_icons_row(first, settings, bt, cx),
        SettingRowId::PromptClockStyle => render_prompt_clock_style_row(first, settings, bt, cx),
        SettingRowId::PromptBlankLine => {
            render_prompt_blank_line_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::PromptSegments => render_prompt_segments_row(first, settings, bt, cx),
        SettingRowId::OptionAsMeta => render_option_as_meta_row(first, settings, defaults, bt, cx),
        SettingRowId::CopyOnSelect => render_copy_on_select_row(first, settings, defaults, bt, cx),
        SettingRowId::TrimTrailingWhitespace => {
            render_trim_whitespace_row(first, settings, defaults, bt, cx)
        }
        SettingRowId::SemanticEscapeChars => {
            render_semantic_chars_row(workspace, first, settings, defaults, bt, window, cx)
        }
        SettingRowId::BellBehavior => render_bell_behavior_row(first, settings, defaults, bt, cx),
        SettingRowId::CloseOnExit => render_close_on_exit_row(first, settings, defaults, bt, cx),
        SettingRowId::InheritCwd => render_inherit_cwd_row(first, settings, defaults, bt, cx),
        SettingRowId::IdleTimeout => render_idle_timeout_row(first, settings, defaults, bt, cx),
        SettingRowId::DefaultShell => {
            render_default_shell_row(workspace, first, settings, bt, window, cx)
        }
        SettingRowId::SessionStorage => render_session_storage_row(first, bt, cx),
        SettingRowId::Diagnostics => render_diagnostics_row(workspace, first, bt, cx),
    }
}

fn render_appearance_mode_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.appearance_mode {
        AppearanceMode::Dark => 0,
        AppearanceMode::Light => 1,
    };
    segmented_card_row(
        "appearance-mode",
        first,
        "Appearance Mode",
        "Switch the Bezel chrome and surface hierarchy between Dark and Light",
        settings.appearance_mode != defaults.appearance_mode,
        ["Dark", "Light"],
        selected_idx,
        bt,
        cx.listener(|this, ix: &usize, _, cx| {
            let mode = if *ix == 1 {
                AppearanceMode::Light
            } else {
                AppearanceMode::Dark
            };
            this.mutate_settings(|s| s.appearance_mode = mode, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.appearance_mode = AppSettings::default().appearance_mode, cx);
            cx.stop_propagation();
        })),
    )
}

fn render_accent_color_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let swatches: Vec<Swatch> = ACCENT_PRESETS
        .iter()
        .map(|spec| {
            let color = spec
                .rgb
                .map(|(hex, _)| rgb_alpha(hex, 0xff))
                .unwrap_or(bt.solid);
            Swatch::fixed(spec.label, color)
        })
        .collect();
    let selected_ix = ACCENT_PRESETS
        .iter()
        .position(|spec| spec.preset == settings.accent_preset);
    let active_label = ACCENT_PRESETS
        .iter()
        .find(|spec| spec.preset == settings.accent_preset)
        .map(|spec| spec.label)
        .unwrap_or("Default");
    let modified = settings.accent_preset != defaults.accent_preset;

    bt.card_row(first)
        .flex_wrap()
        .justify_between()
        .gap_x(px(12.0))
        .gap_y(px(8.0))
        .child(
            row_label(
                "accent-color",
                "Accent Color",
                "Highlights active focus rings, indicators, and interactive selections",
                modified,
                bt,
                Some(cx.listener(|this, _, _, cx| {
                    this.mutate_settings(
                        |s| s.accent_preset = AppSettings::default().accent_preset,
                        cx,
                    );
                    cx.stop_propagation();
                })),
            )
            .min_w(px(180.0)),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(bt.badge(active_label))
                .child(bt.swatch_picker(
                    "settings-accent-swatches",
                    &swatches,
                    selected_ix,
                    None,
                    cx.listener(|this, ix: &usize, _, cx| {
                        if let Some(spec) = ACCENT_PRESETS.get(*ix) {
                            let preset = spec.preset;
                            this.mutate_settings(|s| s.accent_preset = preset, cx);
                        }
                        cx.stop_propagation();
                    }),
                )),
        )
        .into_any_element()
}

fn render_ui_density_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.ui_density {
        UiDensity::Compact => 0,
        UiDensity::Comfortable => 1,
        UiDensity::Spacious => 2,
    };
    segmented_card_row(
        "ui-density",
        first,
        "UI Density",
        "Scales sidebar rows and split pane gutters",
        settings.ui_density != defaults.ui_density,
        ["Compact", "Normal", "Spacious"],
        selected_idx,
        bt,
        cx.listener(|this, ix: &usize, _, cx| {
            let density = match *ix {
                0 => UiDensity::Compact,
                2 => UiDensity::Spacious,
                _ => UiDensity::Comfortable,
            };
            this.mutate_settings(
                |s| {
                    s.ui_density = density;
                    let (pad_x, pad_y, margin) = match density {
                        UiDensity::Compact => (8.0, 8.0, 4.0),
                        UiDensity::Comfortable => (12.0, 12.0, 8.0),
                        UiDensity::Spacious => (18.0, 16.0, 14.0),
                    };
                    s.pane_padding = pad_x;
                    s.pane_padding_y = pad_y;
                    s.pane_margin = margin;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            let def = AppSettings::default();
            this.mutate_settings(
                |s| {
                    s.ui_density = def.ui_density;
                    s.pane_padding = def.pane_padding;
                    s.pane_padding_y = def.pane_padding_y;
                    s.pane_margin = def.pane_margin;
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_app_zoom_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let pct = settings.app_zoom_percent();
    let min_pct = (MIN_APP_ZOOM * 100.0).round() as u16;
    let max_pct = (MAX_APP_ZOOM * 100.0).round() as u16;
    let control = tern_stepper(
        "app-zoom",
        format!("{pct} %"),
        pct > min_pct,
        pct < max_pct,
        cx.listener(|this, _, window, cx| {
            this.step_app_zoom(-0.05, window, cx);
            cx.stop_propagation();
        }),
        cx.listener(|this, _, window, cx| {
            this.step_app_zoom(0.05, window, cx);
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "app-zoom",
        first,
        "App Zoom",
        "Scale the entire interface, chrome, and terminals (70%–175%). Shortcuts: ⌘+ / ⌘- / ⌘0.",
        pct != defaults.app_zoom_percent(),
        Some(cx.listener(|this, _, window, cx| {
            this.reset_app_zoom(window, cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_chrome_contrast_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let pct = (settings.chrome_contrast * 100.0).round() as u16;
    let default_pct = (defaults.chrome_contrast * 100.0).round() as u16;
    let min_pct = (MIN_CHROME_CONTRAST * 100.0).round() as u16;
    let max_pct = (MAX_CHROME_CONTRAST * 100.0).round() as u16;
    let control = tern_stepper(
        "chrome-contrast",
        format!("{pct} %"),
        pct > min_pct,
        pct < max_pct,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.set_chrome_contrast(s.chrome_contrast - 0.10), cx);
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.set_chrome_contrast(s.chrome_contrast + 0.10), cx);
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "chrome-contrast",
        first,
        "Chrome Contrast",
        "Adjust UI border, divider, and surface contrast (70%–140%, step 10%).",
        pct != default_pct,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.set_chrome_contrast(DEFAULT_CHROME_CONTRAST), cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_floating_cards_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    toggle_card_row(
        "floating-cards",
        first,
        "Floating Pane Cards",
        "Rounded split pane containers (off = flat edge-to-edge hairlines)",
        settings.floating_cards,
        settings.floating_cards != defaults.floating_cards,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.floating_cards = !s.floating_cards, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.floating_cards = AppSettings::default().floating_cards,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_window_opacity_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "win-opacity",
        first,
        "Window Glass Tint",
        "Darkness of the blurred macOS vibrancy backdrop",
        settings.window_opacity,
        SLIDER_WINDOW_OPACITY,
        format!("{}%", (settings.window_opacity * 100.0).round() as u32),
        (settings.window_opacity - defaults.window_opacity).abs() > 0.005,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.window_opacity = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.window_opacity = AppSettings::default().window_opacity,
                cx,
            )
        },
    )
}

fn render_pane_opacity_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "pane-opacity",
        first,
        "Terminal Pane Opacity",
        "0% shows the workspace background. 100% uses a solid terminal background.",
        settings.pane_opacity,
        SLIDER_PANE_OPACITY,
        format!("{}%", (settings.pane_opacity * 100.0).round() as u32),
        (settings.pane_opacity - defaults.pane_opacity).abs() > 0.005,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.pane_opacity = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.pane_opacity = AppSettings::default().pane_opacity,
                cx,
            )
        },
    )
}

fn render_unfocused_opacity_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "unfocused-dim",
        first,
        "Unfocused Split Opacity",
        "Subtly dims inactive split panes so the focused pane stands out (100% = off)",
        settings.unfocused_pane_opacity,
        SLIDER_UNFOCUSED_OPACITY,
        format!("{}%", (settings.unfocused_pane_opacity * 100.0).round() as u32),
        (settings.unfocused_pane_opacity - defaults.unfocused_pane_opacity).abs() > 0.005,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.unfocused_pane_opacity = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.unfocused_pane_opacity = AppSettings::default().unfocused_pane_opacity,
                cx,
            )
        },
    )
}

fn render_pane_radius_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "pane-radius",
        first,
        "Pane Corner Radius",
        "Corner rounding of floating split pane containers",
        settings.pane_radius,
        SLIDER_PANE_RADIUS,
        format!("{:.0} px", settings.pane_radius),
        (settings.pane_radius - defaults.pane_radius).abs() > 0.25,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.pane_radius = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.pane_radius = AppSettings::default().pane_radius,
                cx,
            )
        },
    )
}

fn render_pane_padding_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "pane-padding",
        first,
        "Inner Terminal Padding (Horizontal)",
        "Left & right breathing room inside terminal panels",
        settings.pane_padding,
        SLIDER_PANE_PADDING,
        format!("{:.0} px", settings.pane_padding),
        (settings.pane_padding - defaults.pane_padding).abs() > 0.25,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.pane_padding = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.pane_padding = AppSettings::default().pane_padding,
                cx,
            )
        },
    )
}

fn render_pane_padding_y_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "pane-padding-y",
        first,
        "Inner Terminal Padding (Vertical)",
        "Top & bottom breathing room inside terminal panels",
        settings.pane_padding_y,
        SLIDER_PANE_PADDING,
        format!("{:.0} px", settings.pane_padding_y),
        (settings.pane_padding_y - defaults.pane_padding_y).abs() > 0.25,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.pane_padding_y = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.pane_padding_y = AppSettings::default().pane_padding_y,
                cx,
            )
        },
    )
}

fn render_pane_margin_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "pane-margin",
        first,
        "Outer Panel Margin",
        "Outer spacing around terminal panels and window edges",
        settings.pane_margin,
        SLIDER_PANE_MARGIN,
        format!("{:.0} px", settings.pane_margin),
        (settings.pane_margin - defaults.pane_margin).abs() > 0.25,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.pane_margin = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.pane_margin = AppSettings::default().pane_margin,
                cx,
            )
        },
    )
}

fn render_contrast_level_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.m3_contrast {
        ContrastLevel::Standard => 0,
        ContrastLevel::Medium => 1,
        ContrastLevel::High => 2,
    };
    segmented_card_row(
        "contrast-level",
        first,
        "Contrast Level",
        "Adjust surface ink legibility (Standard, Medium, or High)",
        settings.m3_contrast != defaults.m3_contrast,
        ["Standard", "Medium", "High"],
        selected_idx,
        bt,
        cx.listener(|this, ix: &usize, _, cx| {
            let level = match *ix {
                1 => ContrastLevel::Medium,
                2 => ContrastLevel::High,
                _ => ContrastLevel::Standard,
            };
            this.mutate_settings(|s| s.m3_contrast = level, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.m3_contrast = AppSettings::default().m3_contrast, cx);
            cx.stop_propagation();
        })),
    )
}

fn render_m3_themes_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let m3_mode = match settings.appearance_mode {
        AppearanceMode::Dark => M3ThemeMode::Dark,
        AppearanceMode::Light => M3ThemeMode::Light,
    };
    let m3_contrast = match settings.m3_contrast {
        ContrastLevel::Standard => M3Contrast::Standard,
        ContrastLevel::Medium => M3Contrast::Medium,
        ContrastLevel::High => M3Contrast::High,
    };
    let hover_bg = bt.surface_raised_hover;

    bt.card_row(first)
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .child(row_label(
            "m3-themes",
            "Material 3 Theme Palettes",
            "Tints surfaces, chrome, terminal background, and accents across the app using OKLCH palettes",
            settings.m3_theme != AppSettings::default().m3_theme && settings.m3_seed_hex.is_none(),
            bt,
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(
                    |s| {
                        s.m3_theme = AppSettings::default().m3_theme;
                        s.m3_seed_hex = None;
                        s.accent_preset = AccentPreset::ThemeDefault;
                    },
                    cx,
                );
                this.settings_m3_seed_input
                    .update(cx, |input, cx| input.clear(cx));
                cx.stop_propagation();
            })),
        ))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(M3_THEMES.iter().map(|meta| {
                    let active =
                        settings.m3_seed_hex.is_none() && settings.m3_theme == meta.slug;
                    let slug = meta.slug;
                    let scheme = meta.id.scheme(m3_mode, m3_contrast);
                    let primary = m3_color_to_hsla(scheme.get(ColorRole::PRIMARY));
                    let on_primary = m3_color_to_hsla(scheme.get(ColorRole::ON_PRIMARY));

                    div()
                        .id(SharedString::from(format!("m3-swatch-{slug}")))
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded_full()
                        .bg(if active {
                            bt.element_active
                        } else {
                            bt.surface
                        })
                        .border_1()
                        .border_color(if active { bt.border_strong } else { bt.border })
                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(
                                |s| {
                                    s.m3_theme = slug.to_string();
                                    s.m3_seed_hex = None;
                                    s.accent_preset = AccentPreset::ThemeDefault;
                                },
                                cx,
                            );
                            this.settings_m3_seed_input
                                .update(cx, |input, cx| input.clear(cx));
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded_full()
                                .bg(primary)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(active, |el| {
                                    el.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(9.0))
                                            .text_color(on_primary),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .child(meta.name),
                        )
                })),
        )
        .into_any_element()
}

fn render_m3_seed_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let active_seed = settings.m3_seed_hex.as_deref();
    let hover_bg = bt.surface_raised_hover;
    let seed_focused = workspace
        .settings_m3_seed_input
        .focus_handle(cx)
        .is_focused(window);

    bt.card_row(first)
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(row_label(
                    "m3-seed-hex",
                    "Dynamic HCT Hex Seed",
                    "Generate a custom surface tint from any #RRGGBB hex color",
                    active_seed.is_some(),
                    bt,
                    Some(cx.listener(|this, _, _, cx| {
                        this.mutate_settings(|s| s.m3_seed_hex = None, cx);
                        this.settings_m3_seed_input
                            .update(cx, |input, cx| input.clear(cx));
                        cx.stop_propagation();
                    })),
                ))
                .when_some(active_seed, |el, hex| {
                    el.child(bt.badge_active(hex.to_string()))
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(CURATED_M3_SEEDS.iter().map(|(label, hex, rgb)| {
                    let is_selected = active_seed.is_some_and(|s| s.eq_ignore_ascii_case(hex));
                    let hex_str = (*hex).to_string();
                    div()
                        .id(SharedString::from(format!("m3-seed-preset-{label}")))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(if is_selected {
                            bt.element_active
                        } else {
                            bt.surface
                        })
                        .border_1()
                        .border_color(if is_selected {
                            bt.border_strong
                        } else {
                            bt.border
                        })
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = hex_str.clone();
                            this.mutate_settings(|s| s.m3_seed_hex = Some(next.clone()), cx);
                            this.settings_m3_seed_input
                                .update(cx, |input, cx| input.set_value(next, cx));
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .size(px(10.0))
                                .rounded_full()
                                .bg(rgb_alpha(*rgb, 0xff)),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(if is_selected { bt.text } else { bt.text_muted })
                                .child(*label),
                        )
                })),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(30.0))
                        .px(px(9.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(if seed_focused { bt.ring } else { bt.border })
                        .flex()
                        .items_center()
                        .child(workspace.settings_m3_seed_input.clone()),
                )
                .child(
                    bt.button("Apply Hex", ButtonStyle::Prominent, None)
                        .id("m3-seed-apply")
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_style(TextStyle::Caption)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_m3_seed_from_input(cx);
                            cx.stop_propagation();
                        })),
                )
                .when(active_seed.is_some(), |el| {
                    el.child(
                        bt.button("Clear", ButtonStyle::Secondary, None)
                            .id("m3-seed-clear")
                            .h(px(28.0))
                            .px(px(10.0))
                            .text_style(TextStyle::Caption)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mutate_settings(|s| s.m3_seed_hex = None, cx);
                                this.settings_m3_seed_input
                                    .update(cx, |input, cx| input.clear(cx));
                                cx.stop_propagation();
                            })),
                    )
                }),
        )
        .into_any_element()
}

fn render_agent_default_backend_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let hover_bg = bt.surface_raised_hover;
    let current = settings.agent_config.default_backend;
    let detected = detect_available_backends_with_config(&settings.agent_config);

    let cards: Vec<AnyElement> = AgentBackend::ENABLED
        .iter()
        .copied()
        .map(|backend| {
            let active = current == backend;
            let info = detected.iter().find(|d| d.backend == backend);
            let installed = info.is_some_and(|d| d.is_installed());
            let acp_ready = info.is_some_and(|d| d.acp_available);
            let badge = if active {
                "default"
            } else if installed && acp_ready {
                "CLI · ACP"
            } else if installed {
                "CLI"
            } else {
                "not found"
            };
            div()
                .id(SharedString::from(format!(
                    "studio-agent-backend-{}",
                    backend.binary_name()
                )))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(if active {
                    bt.accent.opacity(0.14)
                } else {
                    bt.surface_raised.opacity(0.45)
                })
                .border_1()
                .border_color(if active { bt.accent } else { bt.border_faint })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.agent_config.default_backend = backend, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .child(status_dot(if installed {
                            bt.success
                        } else {
                            bt.text_faint.opacity(0.35)
                        }))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .truncate()
                                .child(backend.display_name()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(if active {
                            bt.accent
                        } else if installed {
                            bt.text_muted
                        } else {
                            bt.text_faint
                        })
                        .child(badge),
                )
                .into_any_element()
        })
        .collect();

    tern_stacked_row(
        "agent-default-backend",
        first,
        "Default coding agent",
        "Coding agent launched for new agent tabs and split panes (OMP by default; Emu and other CLIs selectable per pane).",
        current != defaults.agent_config.default_backend,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.default_backend =
                        AppSettings::default().agent_config.default_backend
                },
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_agent_protocol_mode_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.agent_config.protocol_mode {
        AgentProtocolMode::Auto => 0,
        AgentProtocolMode::Acp => 1,
        AgentProtocolMode::JsonStream => 2,
    };
    let control = tern_segmented(
        "agent-protocol-mode",
        ["Auto", "ACP", "CLI"],
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            let mode = match *ix {
                1 => AgentProtocolMode::Acp,
                2 => AgentProtocolMode::JsonStream,
                _ => AgentProtocolMode::Auto,
            };
            this.mutate_settings(|s| s.agent_config.protocol_mode = mode, cx);
        }),
        bt,
    );
    tern_row(
        "agent-protocol-mode",
        first,
        "Protocol mode",
        "Default transport for agent panes: Auto (best native), ACP (JSON-RPC 2.0 stdio), or CLI (headless JSON).",
        settings.agent_config.protocol_mode != defaults.agent_config.protocol_mode,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.protocol_mode =
                        AppSettings::default().agent_config.protocol_mode
                },
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_agent_permission_mode_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.agent_config.default_mode {
        AgentMode::Auto => 0,
        AgentMode::AcceptEdits => 1,
        AgentMode::Plan => 2,
        AgentMode::Bypass => 3,
    };
    let control = tern_segmented(
        "agent-permission-mode",
        ["Auto", "Accept Edits", "Plan", "Bypass"],
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            let mode = match *ix {
                1 => AgentMode::AcceptEdits,
                2 => AgentMode::Plan,
                3 => AgentMode::Bypass,
                _ => AgentMode::Auto,
            };
            this.mutate_settings(|s| s.agent_config.default_mode = mode, cx);
        }),
        bt,
    );
    tern_row(
        "agent-permission-mode",
        first,
        "Permission mode",
        "Approval policy applied when launching new agent turns.",
        settings.agent_config.default_mode != defaults.agent_config.default_mode,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.default_mode = AppSettings::default().agent_config.default_mode,
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_tern_agent_input_row(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    input: &gpui::Entity<crate::components::text_input::TextInput>,
    modified: bool,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
    on_clear: impl Fn(&mut WorkspaceView, &mut Context<WorkspaceView>) + Copy + 'static,
) -> AnyElement {
    let focused = input.focus_handle(cx).is_focused(window);
    tern_row(
        id,
        first,
        title,
        description,
        modified,
        Some(cx.listener(move |this, _, _, cx| {
            on_clear(this, cx);
            cx.stop_propagation();
        })),
        tern_text_input_box(input.clone(), focused, false, Some(px(240.0)), bt).into_any_element(),
        bt,
    )
}

fn render_agent_pi_binary_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    render_tern_agent_input_row(
        "agent-pi-binary",
        first,
        "Custom pi binary",
        "Override the auto-detected pi executable path (empty uses PATH lookup).",
        &workspace.settings_pi_binary_input,
        settings.agent_config.custom_pi_binary != defaults.agent_config.custom_pi_binary,
        bt,
        window,
        cx,
        |this, cx| {
            this.mutate_settings(|s| s.agent_config.custom_pi_binary = None, cx);
            this.settings_pi_binary_input
                .update(cx, |input, cx| input.set_value("", cx));
        },
    )
}

fn render_pi_sync_json_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let enabled = settings.agent_config.pi.sync_to_pi_json;
    let modified = enabled != defaults.agent_config.pi.sync_to_pi_json;
    let sync_status = workspace.pi_sync_status.clone();

    let right_controls = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            bt.button("Sync Now", ButtonStyle::Ghost, None)
                .id("pi-sync-now-btn")
                .h(px(26.0))
                .px(px(8.0))
                .text_style(TextStyle::Caption)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sync_pi_settings_now(cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            bt.button("Import", ButtonStyle::Ghost, None)
                .id("pi-import-now-btn")
                .h(px(26.0))
                .px(px(8.0))
                .text_style(TextStyle::Caption)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.import_pi_settings_now(cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            bt.toggle(enabled)
                .id("studio-toggle-pi-sync-json")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_config.pi.sync_to_pi_json =
                                !s.agent_config.pi.sync_to_pi_json;
                        },
                        cx,
                    );
                    cx.stop_propagation();
                })),
        )
        .into_any_element();

    let desc: SharedString = match sync_status {
        Some(status) => format!(
            "Atomically sync Emu settings to ~/.omp/agent/config.yml (and ~/.pi/agent/settings.json). Status: {status}"
        )
        .into(),
        None => "Atomically sync Emu runtime settings to ~/.omp/agent/config.yml (or ~/.pi/agent/settings.json fallback)."
            .into(),
    };

    tern_row(
        "pi-sync-json",
        first,
        "Sync ~/.omp/agent/config.yml",
        desc,
        modified,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.pi.sync_to_pi_json =
                        AppSettings::default().agent_config.pi.sync_to_pi_json;
                },
                cx,
            );
            cx.stop_propagation();
        })),
        right_controls,
        bt,
    )
}

fn render_emu_bundled_extension_rows(
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    EMU_EXTENSIONS
        .iter()
        .enumerate()
        .map(|(idx, spec)| {
            let ext_id = spec.id;
            let enabled = is_emu_extension_enabled(
                ext_id,
                &settings.agent_config.emu_extensions_disabled,
            );
            let title: SharedString = spec.name.into();
            let desc: SharedString =
                format!("{} · Provides: {}", spec.description, spec.provides).into();
            tern_toggle_row(
                ext_id,
                idx == 0,
                title,
                desc,
                enabled,
                !enabled,
                bt,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(
                        |s| {
                            if let Some(pos) = s
                                .agent_config
                                .emu_extensions_disabled
                                .iter()
                                .position(|d| d.trim() == ext_id)
                            {
                                s.agent_config.emu_extensions_disabled.remove(pos);
                            } else {
                                s.agent_config
                                    .emu_extensions_disabled
                                    .push(ext_id.to_string());
                            }
                        },
                        cx,
                    );
                    cx.stop_propagation();
                }),
                Some(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_config
                                .emu_extensions_disabled
                                .retain(|d| d.trim() != ext_id);
                        },
                        cx,
                    );
                    cx.stop_propagation();
                })),
            )
        })
        .collect()
}

fn render_emu_bundled_extensions_search_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let enabled_count = EMU_EXTENSIONS
        .iter()
        .filter(|spec| {
            is_emu_extension_enabled(spec.id, &settings.agent_config.emu_extensions_disabled)
        })
        .count();
    let total = EMU_EXTENSIONS.len();
    let modified = !settings.agent_config.emu_extensions_disabled.is_empty();
    let summary: SharedString = format!(
        "{enabled_count} of {total} bundled extensions enabled (loaded via -e on stock pi without modifying ~/.pi or ~/.omp)."
    )
    .into();
    let rows = render_emu_bundled_extension_rows(settings, bt, cx);
    tern_row(
        "emu-bundled-extensions",
        first,
        "Bundled Emu Extensions",
        summary,
        modified,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.emu_extensions_disabled.clear(),
                cx,
            );
            cx.stop_propagation();
        })),
        div()
            .w_full()
            .rounded(px(9.0))
            .bg(bt.surface_raised.opacity(0.4))
            .border_1()
            .border_color(bt.border_faint)
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element(),
        bt,
    )
}

fn render_agent_extra_flags_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    render_tern_agent_input_row(
        "agent-extra-flags",
        first,
        "Extra CLI flags",
        "Additional space-separated arguments forwarded when spawning agent CLIs.",
        &workspace.settings_agent_flags_input,
        settings.agent_config.extra_cli_flags != defaults.agent_config.extra_cli_flags,
        bt,
        window,
        cx,
        |this, cx| {
            this.mutate_settings(|s| s.agent_config.extra_cli_flags.clear(), cx);
            this.settings_agent_flags_input
                .update(cx, |input, cx| input.clear(cx));
        },
    )
}

fn render_agent_auto_fold_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-auto-fold",
        first,
        "Fold completed tools",
        "Collapse consecutive finished tool calls into a compact summary group.",
        settings.agent_config.auto_fold_tools,
        settings.agent_config.auto_fold_tools != defaults.agent_config.auto_fold_tools,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.auto_fold_tools = !s.agent_config.auto_fold_tools,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.auto_fold_tools =
                        AppSettings::default().agent_config.auto_fold_tools
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_inline_diffs_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-inline-diffs",
        first,
        "Inline diffs",
        "Render syntax-tinted unified diff hunks inside Edit and Write tool cards.",
        settings.agent_config.inline_tool_diffs,
        settings.agent_config.inline_tool_diffs != defaults.agent_config.inline_tool_diffs,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.inline_tool_diffs = !s.agent_config.inline_tool_diffs,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.inline_tool_diffs =
                        AppSettings::default().agent_config.inline_tool_diffs
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_thinking_visibility_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.agent_config.thinking_visibility {
        ThinkingVisibility::Collapsed => 0,
        ThinkingVisibility::Expanded => 1,
        ThinkingVisibility::Hidden => 2,
    };
    let control = tern_segmented(
        "agent-thinking-visibility",
        ["Collapsed", "Expanded", "Hidden"],
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            let vis = match *ix {
                1 => ThinkingVisibility::Expanded,
                2 => ThinkingVisibility::Hidden,
                _ => ThinkingVisibility::Collapsed,
            };
            this.mutate_settings(
                |s| {
                    s.agent_config.thinking_visibility = vis;
                    match vis {
                        ThinkingVisibility::Hidden => {
                            s.agent_config.pi.hide_thinking_block = true;
                            s.agent_config.pi.model.expand_thinking_blocks = false;
                            s.agent_surface.thinking_style = term_core::AgentThinkingStyle::Hidden;
                        }
                        ThinkingVisibility::Expanded => {
                            s.agent_config.pi.hide_thinking_block = false;
                            s.agent_config.pi.model.expand_thinking_blocks = true;
                            s.agent_surface.thinking_style =
                                term_core::AgentThinkingStyle::Expanded;
                        }
                        ThinkingVisibility::Collapsed => {
                            s.agent_config.pi.hide_thinking_block = false;
                            s.agent_config.pi.model.expand_thinking_blocks = false;
                            s.agent_surface.thinking_style =
                                term_core::AgentThinkingStyle::TernNarrative;
                        }
                    }
                },
                cx,
            );
        }),
        bt,
    );
    tern_row(
        "agent-thinking-visibility",
        first,
        "Thinking blocks",
        "Default visibility for reasoning and extended thinking blocks in transcripts.",
        settings.agent_config.thinking_visibility != defaults.agent_config.thinking_visibility,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = AppSettings::default().agent_config.thinking_visibility;
                    s.agent_config.thinking_visibility = def;
                    s.agent_config.pi.hide_thinking_block = false;
                    s.agent_config.pi.model.expand_thinking_blocks = false;
                    s.agent_surface.thinking_style = term_core::AgentThinkingStyle::TernNarrative;
                },
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_agent_show_plan_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-show-plan",
        first,
        "Live plan progress",
        "Display the structured plan checklist above the composer while an agent runs.",
        settings.agent_config.show_plan_widget,
        settings.agent_config.show_plan_widget != defaults.agent_config.show_plan_widget,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.show_plan_widget = !s.agent_config.show_plan_widget,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.show_plan_widget =
                        AppSettings::default().agent_config.show_plan_widget
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_show_context_hud_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-show-context-hud",
        first,
        "Context usage meter",
        "Show attached context chips and the live context window fill meter.",
        settings.agent_config.show_context_hud,
        settings.agent_config.show_context_hud != defaults.agent_config.show_context_hud,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.show_context_hud = !s.agent_config.show_context_hud;
                    s.agent_surface.segments.show_context_meter = s.agent_config.show_context_hud;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = AppSettings::default().agent_config.show_context_hud;
                    s.agent_config.show_context_hud = def;
                    s.agent_surface.segments.show_context_meter = def;
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_show_token_cost_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-show-token-cost",
        first,
        "Token & cost counters",
        "Display input/output token usage and estimated USD spend in the agent footer.",
        settings.agent_config.show_token_cost,
        settings.agent_config.show_token_cost != defaults.agent_config.show_token_cost,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.show_token_cost = !s.agent_config.show_token_cost;
                    s.agent_surface.segments.show_cost_pill = s.agent_config.show_token_cost;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = AppSettings::default().agent_config.show_token_cost;
                    s.agent_config.show_token_cost = def;
                    s.agent_surface.segments.show_cost_pill = def;
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_show_avatars_orb_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-show-avatars-orb",
        first,
        "Animated orb & avatars",
        "Render the live activity orb and backend identity avatars on transcript turns.",
        settings.agent_config.show_avatars_and_orb,
        settings.agent_config.show_avatars_and_orb != defaults.agent_config.show_avatars_and_orb,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.agent_config.show_avatars_and_orb = !s.agent_config.show_avatars_and_orb,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.show_avatars_and_orb =
                        AppSettings::default().agent_config.show_avatars_and_orb
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_compact_transcript_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "agent-compact-transcript",
        first,
        "Compact density",
        "Tighten vertical padding between transcript messages and tool rows.",
        settings.agent_config.compact_transcript,
        settings.agent_config.compact_transcript != defaults.agent_config.compact_transcript,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.agent_config.compact_transcript = !s.agent_config.compact_transcript;
                    s.agent_surface.density = if s.agent_config.compact_transcript {
                        term_core::AgentLayoutDensity::Compact
                    } else {
                        term_core::AgentLayoutDensity::Balanced
                    };
                    s.agent_config.pi.appearance.tight_layout = s.agent_config.compact_transcript;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = AppSettings::default().agent_config.compact_transcript;
                    s.agent_config.compact_transcript = def;
                    s.agent_surface.density = if def {
                        term_core::AgentLayoutDensity::Compact
                    } else {
                        term_core::AgentLayoutDensity::Balanced
                    };
                    s.agent_config.pi.appearance.tight_layout = def;
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_agent_omp_binary_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    render_tern_agent_input_row(
        "agent-omp-binary",
        first,
        "Custom omp binary",
        "Override the auto-detected omp executable path (empty uses PATH lookup).",
        &workspace.settings_omp_binary_input,
        settings.agent_config.custom_omp_binary != defaults.agent_config.custom_omp_binary,
        bt,
        window,
        cx,
        |this, cx| {
            this.mutate_settings(|s| s.agent_config.custom_omp_binary = None, cx);
            this.settings_omp_binary_input
                .update(cx, |input, cx| input.clear(cx));
        },
    )
}

fn render_font_family_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let fonts = [
        "Geist Mono",
        "Menlo",
        "SF Mono",
        "JetBrainsMono Nerd Font",
        "MesloLGS NF",
        "Fira Code",
        "Cascadia Code",
        "Monaco",
    ];
    let hover_bg = bt.surface_raised_hover;

    bt.card_row(first)
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .child(row_label(
            "font-family",
            "Font Family",
            "Monospace typeface used inside terminal panes",
            settings.font_family != defaults.font_family,
            bt,
            Some(cx.listener(|this, _, _, cx| {
                this.mutate_settings(|s| s.font_family = AppSettings::default().font_family, cx);
                cx.stop_propagation();
            })),
        ))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(fonts.into_iter().map(|family| {
                    let active = settings.font_family == family;
                    let family_owned = family.to_string();
                    div()
                        .id(SharedString::from(format!("studio-font-{family}")))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(if active {
                            bt.element_active
                        } else {
                            bt.surface
                        })
                        .border_1()
                        .border_color(if active { bt.border_strong } else { bt.border })
                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                        .text_style(TextStyle::Callout)
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = family_owned.clone();
                            this.mutate_settings(move |s| s.font_family = next, cx);
                            cx.stop_propagation();
                        }))
                        .child(family)
                })),
        )
        .into_any_element()
}

fn render_font_size_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "studio-font-size",
        first,
        "Font Size",
        "Adjust live with ⌘+ / ⌘- / ⌘0 anytime",
        settings.font_size,
        SLIDER_FONT_SIZE,
        format!("{:.1} px", settings.font_size),
        (settings.font_size - defaults.font_size).abs() > 0.1,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.font_size = val, cx),
        |this, cx| this.mutate_settings(|s| s.font_size = AppSettings::default().font_size, cx),
    )
}

fn render_line_height_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "studio-line-height",
        first,
        "Line Height",
        "Vertical cell spacing multiplier",
        settings.line_height_multiplier,
        SLIDER_LINE_HEIGHT,
        format!("{:.2}×", settings.line_height_multiplier),
        (settings.line_height_multiplier - defaults.line_height_multiplier).abs() > 0.01,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.line_height_multiplier = val, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.line_height_multiplier = AppSettings::default().line_height_multiplier,
                cx,
            )
        },
    )
}

fn render_bold_is_bright_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    toggle_card_row(
        "bold-bright",
        first,
        "Bold Text Uses Bright Colors",
        "Promotes ANSI colors 0–7 to bright 8–15 when bold",
        settings.bold_is_bright,
        settings.bold_is_bright != defaults.bold_is_bright,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.bold_is_bright = !s.bold_is_bright, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.bold_is_bright = AppSettings::default().bold_is_bright,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_cursor_shape_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.cursor_shape {
        CursorStyleSetting::Block => 0,
        CursorStyleSetting::Beam => 1,
        CursorStyleSetting::Underline => 2,
    };
    let control = tern_segmented(
        "cursor-shape",
        ["Block", "Beam", "Underline"],
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            let shape = match *ix {
                1 => CursorStyleSetting::Beam,
                2 => CursorStyleSetting::Underline,
                _ => CursorStyleSetting::Block,
            };
            this.mutate_settings(|s| s.cursor_shape = shape, cx);
        }),
        bt,
    );
    tern_row(
        "cursor-shape",
        first,
        "Cursor shape",
        "Live-applied to all open terminal panes (hollow when unfocused).",
        settings.cursor_shape != defaults.cursor_shape,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.cursor_shape = AppSettings::default().cursor_shape, cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_cursor_blink_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "cursor-blink",
        first,
        "Blinking cursor",
        "Gentle 530ms blink when focused (solid while typing).",
        settings.cursor_blink,
        settings.cursor_blink != defaults.cursor_blink,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.cursor_blink = !s.cursor_blink, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.cursor_blink = AppSettings::default().cursor_blink, cx);
            cx.stop_propagation();
        })),
    )
}

// =============================================================================
// Terminal — Scrolling Rows
// =============================================================================

fn render_smooth_scrolling_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "smooth-scrolling",
        first,
        "Smooth scrolling",
        "Ease mouse-wheel steps in terminals, files, lists and canvases. Off, scrolling is immediate and terminals scroll by whole rows.",
        settings.smooth_scrolling,
        settings.smooth_scrolling != defaults.smooth_scrolling,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.smooth_scrolling = !s.smooth_scrolling, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.smooth_scrolling = AppSettings::default().smooth_scrolling,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_elastic_overscroll_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "elastic-overscroll",
        first,
        "Elastic overscroll",
        "Stretch and spring back when scrolling past the edges of terminals, files, lists and canvases.",
        settings.elastic_overscroll,
        settings.elastic_overscroll != defaults.elastic_overscroll,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.elastic_overscroll = !s.elastic_overscroll, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.elastic_overscroll = AppSettings::default().elastic_overscroll,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_scrollbar_visibility_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = ScrollbarVisibility::ALL
        .iter()
        .position(|&v| v == settings.scrollbar_visibility)
        .unwrap_or(0);
    let control = tern_segmented(
        "scrollbar-visibility",
        ScrollbarVisibility::ALL.iter().map(|v| v.label()),
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            if let Some(&vis) = ScrollbarVisibility::ALL.get(*ix) {
                this.mutate_settings(|s| s.scrollbar_visibility = vis, cx);
            }
        }),
        bt,
    );
    tern_row(
        "scrollbar-visibility",
        first,
        "Scrollbar",
        "When terminals show their draggable scrollbar. Automatic shows it while scrolling or when the pointer nears the right edge.",
        settings.scrollbar_visibility != defaults.scrollbar_visibility,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scrollbar_visibility = AppSettings::default().scrollbar_visibility,
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_three_finger_swipes_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "three-finger-swipes",
        first,
        "Three-finger swipes",
        "Swipe down with three fingers on the trackpad to peek at tabs, or left/right to switch tabs.",
        settings.three_finger_swipes,
        settings.three_finger_swipes != defaults.three_finger_swipes,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.three_finger_swipes = !s.three_finger_swipes, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.three_finger_swipes = AppSettings::default().three_finger_swipes,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_scroll_multiplier_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let pct = settings.scroll_speed_percent;
    let control = tern_stepper(
        "scroll-speed",
        format!("{pct} %"),
        pct > 25,
        pct < 300,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let next = step_scroll_speed_percent(s.scroll_speed_percent, -10);
                    s.scroll_speed_percent = next;
                    s.scroll_multiplier = 1.0;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let next = step_scroll_speed_percent(s.scroll_speed_percent, 10);
                    s.scroll_speed_percent = next;
                    s.scroll_multiplier = 1.0;
                },
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "scroll-speed",
        first,
        "Scroll speed",
        "How far the mouse wheel and trackpad scroll terminals, files, lists and canvases, against the system's own speed.",
        pct != defaults.scroll_speed_percent,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = AppSettings::default();
                    s.scroll_speed_percent = def.scroll_speed_percent;
                    s.scroll_multiplier = def.scroll_multiplier;
                },
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_scrollback_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let lines = settings.scrollback_lines;
    let control = tern_stepper(
        "scrollback-lines",
        format!("{} lines", format_with_commas(lines as u64)),
        lines > 500,
        lines < 500_000,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scrollback_lines = step_scrollback_lines(s.scrollback_lines, false),
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scrollback_lines = step_scrollback_lines(s.scrollback_lines, true),
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "scrollback-lines",
        first,
        "Scrollback",
        "Lines each terminal keeps in memory; lowering it frees the oldest at once.",
        lines != defaults.scrollback_lines,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scrollback_lines = AppSettings::default().scrollback_lines,
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_scroll_on_input_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "scroll-on-input",
        first,
        "Scroll to bottom on input",
        "Snap viewport to the live prompt when typing or pasting.",
        settings.scroll_to_bottom_on_input,
        settings.scroll_to_bottom_on_input != defaults.scroll_to_bottom_on_input,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scroll_to_bottom_on_input = !s.scroll_to_bottom_on_input,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.scroll_to_bottom_on_input = AppSettings::default().scroll_to_bottom_on_input,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

// =============================================================================
// Terminal — Programs Rows
// =============================================================================

fn render_native_program_surfaces_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "native-program-surfaces",
        first,
        "Native program surfaces",
        "Programs that speak the Tern Surface Protocol (pi / omp) draw native views. Off, they draw in cells.",
        settings.native_program_surfaces,
        settings.native_program_surfaces != defaults.native_program_surfaces,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_program_surfaces = !s.native_program_surfaces,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_program_surfaces = AppSettings::default().native_program_surfaces,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_native_command_output_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "native-command-output",
        first,
        "Native command output",
        "Show recognized commands (git, ls, cargo, docker...) as native views; raw output stays one click away.",
        settings.native_command_output,
        settings.native_command_output != defaults.native_command_output,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.native_command_output = !s.native_command_output, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_command_output = AppSettings::default().native_command_output,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_fold_output_longer_than_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let lines = settings.fold_output_longer_than;
    let control = tern_stepper(
        "fold-output-longer-than",
        format_fold_output_lines(lines),
        lines > 0,
        lines < 500_000,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.fold_output_longer_than = step_fold_output_lines(s.fold_output_longer_than, false),
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.fold_output_longer_than = step_fold_output_lines(s.fold_output_longer_than, true),
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "fold-output-longer-than",
        first,
        "Fold output longer than",
        "A command's longer output folds to its first and last lines once it finishes. Never: every line stays.",
        lines != defaults.fold_output_longer_than,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.fold_output_longer_than = AppSettings::default().fold_output_longer_than,
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_native_completion_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "native-completion",
        first,
        "Native completion",
        "Show Tab completions in a native popover; the shell still decides what completes.",
        settings.native_completion,
        settings.native_completion != defaults.native_completion,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.native_completion = !s.native_completion, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_completion = AppSettings::default().native_completion,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_terminal_ide_composer_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "terminal-ide-composer",
        first,
        "Terminal IDE Command Composer",
        "Terminaste-style bottom command composer with live completions and automatic hiding in alt-screen TUIs (vim, htop, claude).",
        settings.terminal_ide_composer_enabled,
        settings.terminal_ide_composer_enabled != defaults.terminal_ide_composer_enabled,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.terminal_ide_composer_enabled = !s.terminal_ide_composer_enabled,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    s.terminal_ide_composer_enabled =
                        AppSettings::default().terminal_ide_composer_enabled
                },
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_native_composer_editing_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "native-composer-editing",
        first,
        "Native composer editing",
        "Select with Shift+arrows or drag in the agent composer, then type over it, ⌘X/⌘C/⌘A.",
        settings.native_composer_editing,
        settings.native_composer_editing != defaults.native_composer_editing,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_composer_editing = !s.native_composer_editing,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.native_composer_editing = AppSettings::default().native_composer_editing,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_autocorrect_in_chat_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "autocorrect-in-chat",
        first,
        "Autocorrect in chat",
        "Suggests and corrects words in pi and agent chat composers.",
        settings.autocorrect_in_chat,
        settings.autocorrect_in_chat != defaults.autocorrect_in_chat,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.autocorrect_in_chat = !s.autocorrect_in_chat, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.autocorrect_in_chat = AppSettings::default().autocorrect_in_chat,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

// =============================================================================
// Terminal — Prompt Studio Rows
// =============================================================================

fn render_native_prompt_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "native-prompt",
        first,
        "Native prompt",
        "Draws the shell's prompt line natively (zsh, bash, fish, nushell and PowerShell), so it never wraps or smears on resize.",
        settings.prompt.enabled,
        settings.prompt.enabled != defaults.prompt.enabled,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.enabled = !s.prompt.enabled, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.enabled = AppSettings::default().prompt.enabled, cx);
            cx.stop_propagation();
        })),
    )
}

fn render_prompt_preset_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let customized = prompt.is_customized();
    let active_preset = prompt.preset;
    let glyph_str = prompt.custom_prompt_glyph.as_str();

    let header_right = if customized {
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(bt.badge_active("Custom"))
                .child(
                    bt.button(
                        format!("Reset to {}", active_preset.label()),
                        ButtonStyle::Ghost,
                        None,
                    )
                    .id("prompt-reset-to-preset")
                    .h(px(24.0))
                    .px(px(8.0))
                    .text_style(TextStyle::Caption)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mutate_settings(|s| s.prompt.apply_preset(s.prompt.preset), cx);
                        cx.stop_propagation();
                    })),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    let sample_left = [PromptSegment::Directory, PromptSegment::Git];
    let sample_right = [PromptSegment::CommandDuration, PromptSegment::Clock];

    let cards: Vec<AnyElement> = PromptPreset::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, preset)| {
            let selected = active_preset == preset;
            let badge = if selected && customized {
                Some("Custom")
            } else {
                None
            };
            let preview = render_prompt_mini_preview(
                preset.defaults(),
                glyph_str,
                &sample_left,
                &sample_right,
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-preset-{idx}")),
                preset.label(),
                preset.subtitle(),
                badge,
                selected,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.apply_preset(preset), cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-preset",
        first,
        "Start from",
        "Choose a curated shell prompt preset as a starting point, then customize any detail below.",
        customized || active_preset != TerminalPromptSettings::default().preset,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt = TerminalPromptSettings::default(), cx);
            cx.stop_propagation();
        })),
        header_right,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(cards)
            .into_any_element(),
        bt,
    )
}

fn render_prompt_custom_glyph_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let current = settings.prompt.custom_prompt_glyph.as_str();
    let modified = current != defaults.prompt.custom_prompt_glyph.as_str();
    let focused = workspace
        .settings_prompt_glyph_input
        .focus_handle(cx)
        .is_focused(window);
    let hover_bg = bt.surface_raised_hover;

    let quick_glyphs = ["❯", "$", "λ", "➜", "›"];
    let control = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .children(quick_glyphs.into_iter().map(|sym| {
            let active = current == sym;
            div()
                .id(SharedString::from(format!("prompt-glyph-pick-{sym}")))
                .w(px(26.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if active { bt.accent } else { bt.border_faint })
                .bg(if active {
                    bt.accent.opacity(0.14)
                } else {
                    bt.surface_raised
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .font_family(bt.font_mono.clone())
                .text_size(px(12.0))
                .text_color(if active { bt.text } else { bt.text_muted })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(
                        |s| s.prompt.custom_prompt_glyph = sym.to_string(),
                        cx,
                    );
                    this.settings_prompt_glyph_input
                        .update(cx, |input, cx| input.set_value(sym, cx));
                    cx.stop_propagation();
                }))
                .child(sym)
        }))
        .child(tern_text_input_box(
            workspace.settings_prompt_glyph_input.clone(),
            focused,
            false,
            Some(px(92.0)),
            bt,
        ))
        .into_any_element();

    tern_row(
        "prompt-custom-glyph",
        first,
        "Your own",
        "Custom prompt symbol (e.g. ❯, $, λ, ➜). Leave empty to use the active preset glyph.",
        modified,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.custom_prompt_glyph.clear(), cx);
            this.settings_prompt_glyph_input
                .update(cx, |input, cx| input.set_value("", cx));
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_prompt_colors_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().colors;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory, PromptSegment::Git];
    let sample_right = [PromptSegment::Clock];

    let cards: Vec<AnyElement> = PromptColorScheme::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, scheme)| {
            let mut spec = base_spec;
            spec.colors = scheme;
            let selected = prompt.colors == scheme;
            let badge = if scheme == preset_default {
                Some("preset")
            } else {
                None
            };
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &sample_right,
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-color-{idx}")),
                scheme.label(),
                None,
                badge,
                selected,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.colors = scheme, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-colors",
        first,
        "Colors",
        "Color palette applied to prompt segments and the input cursor.",
        prompt.colors != preset_default,
        Some(cx.listener(move |this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.colors = s.prompt.preset.defaults().colors, cx);
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_fill_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().fill;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory, PromptSegment::Git];

    let cards: Vec<AnyElement> = PromptFill::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, fill)| {
            let mut spec = base_spec;
            spec.fill = fill;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-fill-{idx}")),
                fill.label(),
                None,
                if fill == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.fill == fill,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.fill = fill, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-fill",
        first,
        "Fill",
        "Draw segments as filled color blocks or clean colored text.",
        prompt.fill != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.fill = s.prompt.preset.defaults().fill, cx);
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_shape_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().shape;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory, PromptSegment::Git];

    let cards: Vec<AnyElement> = PromptShape::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, shape)| {
            let mut spec = base_spec;
            spec.fill = PromptFill::Blocks;
            spec.shape = shape;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-shape-{idx}")),
                shape.label(),
                None,
                if shape == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.shape == shape,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.shape = shape, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-shape",
        first,
        "Shape",
        "Segment cap geometry for block-filled prompts.",
        prompt.shape != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.shape = s.prompt.preset.defaults().shape, cx);
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_frame_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().frame;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory, PromptSegment::Git];

    let cards: Vec<AnyElement> = PromptFrame::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, frame)| {
            let mut spec = base_spec;
            spec.frame = frame;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-frame-{idx}")),
                frame.label(),
                None,
                if frame == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.frame == frame,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.frame = frame, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-frame",
        first,
        "Frame",
        "Optional box-drawing connector linking the info line to the input line.",
        prompt.frame != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.frame = s.prompt.preset.defaults().frame, cx);
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_separators_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().separators;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory, PromptSegment::Git];

    let cards: Vec<AnyElement> = PromptSeparator::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, sep)| {
            let mut spec = base_spec;
            spec.fill = PromptFill::Text;
            spec.separators = sep;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-sep-{idx}")),
                sep.label(),
                None,
                if sep == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.separators == sep,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.separators = sep, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-separators",
        first,
        "Separators",
        "Divider placed between adjacent text-style prompt segments.",
        prompt.separators != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.prompt.separators = s.prompt.preset.defaults().separators,
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_git_style_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().git_style;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Git];

    let cards: Vec<AnyElement> = PromptGitStyle::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, style)| {
            let mut spec = base_spec;
            spec.git_style = style;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-git-{idx}")),
                style.label(),
                None,
                if style == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.git_style == style,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.git_style = style, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-git-style",
        first,
        "Git",
        "How branch name and dirty/staged/untracked indicators appear in Git repositories.",
        prompt.git_style != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.prompt.git_style = s.prompt.preset.defaults().git_style,
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_directory_style_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().directory_style;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::Directory];

    let cards: Vec<AnyElement> = PromptDirectoryStyle::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, style)| {
            let mut spec = base_spec;
            spec.directory_style = style;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-dir-{idx}")),
                style.label(),
                None,
                if style == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.directory_style == style,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.directory_style = style, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-dir-style",
        first,
        "Directory",
        "How much of the current working directory path to display.",
        prompt.directory_style != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.prompt.directory_style = s.prompt.preset.defaults().directory_style,
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_icons_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().icons;
    let base_spec = prompt.style_spec();
    let sample_left = [PromptSegment::OsIcon, PromptSegment::Directory, PromptSegment::Git];

    let cards: Vec<AnyElement> = [(true, "On"), (false, "Off")]
        .into_iter()
        .map(|(enabled, label)| {
            let mut spec = base_spec;
            spec.icons = enabled;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &sample_left,
                &[],
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-icons-{label}")),
                label,
                None,
                if enabled == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.icons == enabled,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.icons = enabled, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-icons",
        first,
        "Icons",
        "Show symbolic icons alongside OS, directory, Git, and runtime segments.",
        prompt.icons != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.icons = s.prompt.preset.defaults().icons, cx);
            cx.stop_propagation();
        })),
        None,
        tern_grid(2, cards),
        bt,
    )
}

fn render_prompt_clock_style_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let preset_default = prompt.preset.defaults().clock_style;
    let base_spec = prompt.style_spec();
    let sample_right = [PromptSegment::Clock];

    let cards: Vec<AnyElement> = PromptClockStyle::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, style)| {
            let mut spec = base_spec;
            spec.clock_style = style;
            let preview = render_prompt_mini_preview(
                spec,
                &prompt.custom_prompt_glyph,
                &[PromptSegment::Directory],
                &sample_right,
                false,
            );
            tern_preview_card(
                SharedString::from(format!("prompt-clock-{idx}")),
                style.label(),
                None,
                if style == preset_default {
                    Some("preset")
                } else {
                    None
                },
                prompt.clock_style == style,
                preview,
                cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.clock_style = style, cx);
                    cx.stop_propagation();
                }),
                bt,
            )
        })
        .collect();

    tern_stacked_row(
        "prompt-clock-style",
        first,
        "Clock",
        "Timestamp format displayed when the Clock segment is enabled.",
        prompt.clock_style != preset_default,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.prompt.clock_style = s.prompt.preset.defaults().clock_style,
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        tern_grid(3, cards),
        bt,
    )
}

fn render_prompt_blank_line_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "prompt-blank-line",
        first,
        "Blank line",
        "A blank line above each prompt, between one command's output and the next prompt.",
        settings.prompt.blank_line,
        settings.prompt.blank_line != defaults.prompt.blank_line,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.prompt.blank_line = !s.prompt.blank_line, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.prompt.blank_line = AppSettings::default().prompt.blank_line,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_prompt_segments_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let prompt = &settings.prompt;
    let defaults = TerminalPromptSettings::default();
    let modified = prompt.left_segments != defaults.left_segments
        || prompt.right_segments != defaults.right_segments;
    let hover_bg = bt.surface_raised_hover;
    let mini_term_bg = rgb_alpha(0x0D1117, 0xFF);

    let live_preview = div()
        .w_full()
        .rounded(px(9.0))
        .bg(mini_term_bg)
        .border_1()
        .border_color(bt.border_faint)
        .px(px(14.0))
        .py(px(12.0))
        .font_family(bt.font_mono.clone())
        .text_size(px(12.0))
        .child(render_prompt_mini_preview(
            prompt.style_spec(),
            &prompt.custom_prompt_glyph,
            &prompt.left_segments,
            &prompt.right_segments,
            prompt.blank_line,
        ));

    let render_side_column = |side_title: &'static str,
                              is_right: bool,
                              segments: &[PromptSegment],
                              cx: &mut Context<WorkspaceView>|
     -> AnyElement {
        let rows: Vec<AnyElement> = segments
            .iter()
            .copied()
            .enumerate()
            .map(|(idx, seg)| {
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .when(idx > 0, |el| el.border_t_1().border_color(bt.border_faint))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(bt.text)
                            .truncate()
                            .child(seg.label()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "prompt-seg-move-{side_title}-{idx}"
                                    )))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(bt.border_faint)
                                    .bg(bt.surface)
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .cursor_pointer()
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            if is_right {
                                                "Move to Left"
                                            } else {
                                                "Move to Right"
                                            },
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_settings(
                                            |s| s.prompt.move_segment_side(seg),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }))
                                    .child(if is_right { "←" } else { "→" }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "prompt-seg-rm-{side_title}-{idx}"
                                    )))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(bt.border_faint)
                                    .bg(bt.surface)
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .cursor_pointer()
                                    .tooltip(|window, cx| Tooltip::text("Hide segment", window, cx))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_settings(
                                            |s| s.prompt.toggle_segment(seg, is_right),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }))
                                    .child("×"),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let has_rows = !rows.is_empty();
        div()
            .flex_1()
            .min_w_0()
            .rounded(px(9.0))
            .bg(bt.surface_raised.opacity(0.45))
            .border_1()
            .border_color(bt.border_faint)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .child(side_title),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(format!("{}", segments.len())),
                    ),
            )
            .when(has_rows, |el| el.children(rows))
            .when(!has_rows, |el| {
                el.child(
                    div()
                        .px(px(10.0))
                        .py(px(12.0))
                        .text_size(px(11.5))
                        .text_color(bt.text_faint)
                        .child("No active segments"),
                )
            })
            .into_any_element()
    };

    let left_col = render_side_column("Left", false, &prompt.left_segments, cx);
    let right_col = render_side_column("Right", true, &prompt.right_segments, cx);

    let inactive_segments: Vec<PromptSegment> = PromptSegment::ALL
        .iter()
        .copied()
        .filter(|seg| !prompt.left_segments.contains(seg) && !prompt.right_segments.contains(seg))
        .collect();

    let add_strip = if !inactive_segments.is_empty() {
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_faint)
                        .child("Available segments"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(inactive_segments.into_iter().enumerate().map(|(idx, seg)| {
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(7.0))
                                .bg(bt.surface_raised.opacity(0.45))
                                .border_1()
                                .border_color(bt.border_faint)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.text_muted)
                                        .child(seg.label()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("prompt-add-left-{idx}")))
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bt.surface)
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .hover(move |s| s.bg(hover_bg))
                                        .text_size(px(10.0))
                                        .text_color(bt.text_muted)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(
                                                |s| s.prompt.toggle_segment(seg, false),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }))
                                        .child("+L"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("prompt-add-right-{idx}")))
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bt.surface)
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .hover(move |s| s.bg(hover_bg))
                                        .text_size(px(10.0))
                                        .text_color(bt.text_muted)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(
                                                |s| s.prompt.toggle_segment(seg, true),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }))
                                        .child("+R"),
                                )
                        })),
                ),
        )
    } else {
        None
    };

    tern_stacked_row(
        "prompt-segments",
        first,
        "Prompt segments",
        "Live combined preview and Left / Right segment placement.",
        modified,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| {
                    let def = TerminalPromptSettings::default();
                    s.prompt.left_segments = def.left_segments;
                    s.prompt.right_segments = def.right_segments;
                },
                cx,
            );
            cx.stop_propagation();
        })),
        None,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(live_preview)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(left_col)
                    .child(right_col),
            )
            .when_some(add_strip, |el, strip| el.child(strip))
            .into_any_element(),
        bt,
    )
}

// =============================================================================
// Terminal — Layout, Padding & Input Rows
// =============================================================================

fn render_terminal_padding_preview_row(
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
) -> AnyElement {
    let pad_x = settings.pane_padding.clamp(0.0, 36.0);
    let pad_y = settings.pane_padding_y.clamp(0.0, 36.0);
    let margin = settings.pane_margin.clamp(0.0, 28.0);
    let mini_term_bg = rgb_alpha(0x0D1117, 0xFF);

    div()
        .w_full()
        .px(px(16.0))
        .py(px(13.0))
        .when(!first, |el| el.border_t_1().border_color(bt.border_faint))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child("Live panel inset preview"),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child(format!(
                            "margin {:.0}px · pad {:.0}×{:.0}px",
                            margin, pad_x, pad_y
                        )),
                ),
        )
        .child(
            div()
                .w_full()
                .rounded(px(9.0))
                .bg(bt.bg.opacity(0.8))
                .border_1()
                .border_color(bt.border_faint)
                .p(px((margin * 0.5).clamp(2.0, 14.0)))
                .child(
                    div()
                        .w_full()
                        .rounded(px(7.0))
                        .bg(mini_term_bg)
                        .border_1()
                        .border_color(bt.accent.opacity(0.35))
                        .px(px((pad_x * 0.6).clamp(4.0, 22.0)))
                        .py(px((pad_y * 0.5).clamp(4.0, 18.0)))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.5))
                        .text_color(rgb_alpha(0xCBD5E1, 0xFF))
                        .child("❯ cargo test --workspace --offline  # 0 failures"),
                ),
        )
        .into_any_element()
}

fn render_pane_padding_stepper_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let val = settings.pane_padding.round();
    let control = tern_stepper(
        "pane-padding-x",
        format!("{val:.0} px"),
        val > 0.0,
        val < 36.0,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_padding = step_f32_clamped(s.pane_padding, -2.0, 0.0, 36.0),
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_padding = step_f32_clamped(s.pane_padding, 2.0, 0.0, 36.0),
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "pane-padding-x",
        first,
        "Inner horizontal padding",
        "Left and right breathing room inside terminal panels (0–36 px).",
        (settings.pane_padding - defaults.pane_padding).abs() > 0.25,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.pane_padding = AppSettings::default().pane_padding, cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_pane_padding_y_stepper_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let val = settings.pane_padding_y.round();
    let control = tern_stepper(
        "pane-padding-y",
        format!("{val:.0} px"),
        val > 0.0,
        val < 36.0,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_padding_y = step_f32_clamped(s.pane_padding_y, -2.0, 0.0, 36.0),
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_padding_y = step_f32_clamped(s.pane_padding_y, 2.0, 0.0, 36.0),
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "pane-padding-y",
        first,
        "Inner vertical padding",
        "Top and bottom breathing room inside terminal panels (0–36 px).",
        (settings.pane_padding_y - defaults.pane_padding_y).abs() > 0.25,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_padding_y = AppSettings::default().pane_padding_y,
                cx,
            );
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_pane_margin_stepper_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let val = settings.pane_margin.round();
    let control = tern_stepper(
        "pane-margin",
        format!("{val:.0} px"),
        val > 0.0,
        val < 28.0,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_margin = step_f32_clamped(s.pane_margin, -2.0, 0.0, 28.0),
                cx,
            );
            cx.stop_propagation();
        }),
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.pane_margin = step_f32_clamped(s.pane_margin, 2.0, 0.0, 28.0),
                cx,
            );
            cx.stop_propagation();
        }),
        bt,
    );
    tern_row(
        "pane-margin",
        first,
        "Outer panel margin",
        "Outer spacing around terminal panels and window edges (0–28 px).",
        (settings.pane_margin - defaults.pane_margin).abs() > 0.25,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.pane_margin = AppSettings::default().pane_margin, cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_option_as_meta_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "studio-opt-meta",
        first,
        "Option key as Meta",
        "Sends ESC prefix for ⌥+key bindings (Emacs, Vim, shell word-jump).",
        settings.option_as_meta,
        settings.option_as_meta != defaults.option_as_meta,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.option_as_meta = !s.option_as_meta, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.option_as_meta = AppSettings::default().option_as_meta,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_copy_on_select_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "studio-copy-sel",
        first,
        "Copy on select",
        "Automatically copy highlighted terminal text on mouse release.",
        settings.copy_on_select,
        settings.copy_on_select != defaults.copy_on_select,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.copy_on_select = !s.copy_on_select, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.copy_on_select = AppSettings::default().copy_on_select,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_trim_whitespace_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tern_toggle_row(
        "trim-trailing",
        first,
        "Trim trailing whitespace",
        "Removes stray spaces at the end of copied lines.",
        settings.trim_trailing_whitespace,
        settings.trim_trailing_whitespace != defaults.trim_trailing_whitespace,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.trim_trailing_whitespace = !s.trim_trailing_whitespace,
                cx,
            );
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.trim_trailing_whitespace = AppSettings::default().trim_trailing_whitespace,
                cx,
            );
            cx.stop_propagation();
        })),
    )
}

fn render_semantic_chars_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let modified = settings.semantic_escape_chars != defaults.semantic_escape_chars;
    let input_focused = workspace
        .settings_semantic_chars_input
        .focus_handle(cx)
        .is_focused(window);

    tern_row(
        "semantic-escape-chars",
        first,
        "Word stop characters",
        "Characters that stop double-click word selection (live-applied).",
        modified,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(
                |s| s.semantic_escape_chars = DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string(),
                cx,
            );
            this.settings_semantic_chars_input.update(cx, |input, cx| {
                input.set_value(DEFAULT_SEMANTIC_ESCAPE_CHARS, cx);
            });
            cx.stop_propagation();
        })),
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(tern_text_input_box(
                workspace.settings_semantic_chars_input.clone(),
                input_focused,
                false,
                Some(px(210.0)),
                bt,
            ))
            .when(modified, |el| {
                el.child(
                    bt.button("Default", ButtonStyle::Ghost, None)
                        .id("reset-semantic-chars")
                        .h(px(26.0))
                        .px(px(8.0))
                        .text_style(TextStyle::Caption)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |s| {
                                    s.semantic_escape_chars =
                                        DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string()
                                },
                                cx,
                            );
                            this.settings_semantic_chars_input.update(cx, |input, cx| {
                                input.set_value(DEFAULT_SEMANTIC_ESCAPE_CHARS, cx);
                            });
                            cx.stop_propagation();
                        })),
                )
            })
            .into_any_element(),
        bt,
    )
}

fn render_bell_behavior_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.bell_behavior {
        BellBehavior::BadgeOnly => 0,
        BellBehavior::VisualFlash => 1,
        BellBehavior::AudibleAndBadge => 2,
        BellBehavior::Silent => 3,
    };
    let control = tern_segmented(
        "bell-behavior",
        ["Badge", "Flash", "Sound", "Silent"],
        selected_idx,
        cx.listener(|this, ix: &usize, _, cx| {
            let behavior = match *ix {
                1 => BellBehavior::VisualFlash,
                2 => BellBehavior::AudibleAndBadge,
                3 => BellBehavior::Silent,
                _ => BellBehavior::BadgeOnly,
            };
            this.mutate_settings(|s| s.bell_behavior = behavior, cx);
        }),
        bt,
    );
    tern_row(
        "bell-behavior",
        first,
        "Bell mode",
        "How BEL (\\a) terminal alerts are presented.",
        settings.bell_behavior != defaults.bell_behavior,
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.bell_behavior = AppSettings::default().bell_behavior, cx);
            cx.stop_propagation();
        })),
        control,
        bt,
    )
}

fn render_close_on_exit_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let selected_idx = match settings.close_on_exit {
        CloseOnExit::KeepOpen => 0,
        CloseOnExit::CloseIfClean => 1,
        CloseOnExit::AlwaysClose => 2,
    };
    segmented_card_row(
        "close-on-exit",
        first,
        "When Process Exits",
        "Close panes automatically or hold with exit status badge",
        settings.close_on_exit != defaults.close_on_exit,
        ["Keep Open", "Clean Only", "Always"],
        selected_idx,
        bt,
        cx.listener(|this, ix: &usize, _, cx| {
            let behavior = match *ix {
                1 => CloseOnExit::CloseIfClean,
                2 => CloseOnExit::AlwaysClose,
                _ => CloseOnExit::KeepOpen,
            };
            this.mutate_settings(|s| s.close_on_exit = behavior, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.close_on_exit = AppSettings::default().close_on_exit, cx);
            cx.stop_propagation();
        })),
    )
}

fn active_override_row(
    workspace: &WorkspaceView,
    category: SettingsCategory,
    settings: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let (path, title, value) = match (category, workspace.active_app_surface()?) {
        (SettingsCategory::Git, PaneSurface::SourceControl(view)) => {
            let root = &view.read(cx).repo_root;
            let collapsed = *settings.scm_untracked_by_root.get(root)?;
            (root.clone(), "This repository", if collapsed { "Collapsed" } else { "Expanded" })
        }
        _ => return None,
    };
    Some(bt.card_row(false)
        .justify_between()
        .child(format!("{title}: {value}"))
        .child(bt.button("Use default", ButtonStyle::Ghost, None)
            .id("app-inherit-default")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.mutate_settings(|s| {
                    s.scm_untracked_by_root.remove(&path);
                }, cx);
            })))
        .into_any_element())
}

#[allow(clippy::too_many_arguments)]
fn render_app_toggle(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    enabled: bool,
    default: bool,
    field: fn(&mut AppSettings) -> &mut bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    toggle_card_row(
        id, first, title, description, enabled, enabled != default, bt,
        cx.listener(move |this, _, _, cx| {
            this.mutate_settings(|s| *field(s) = !enabled, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(move |this, _, _, cx| {
            this.mutate_settings(|s| *field(s) = default, cx);
            cx.stop_propagation();
        })),
    )
}

fn render_inherit_cwd_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    toggle_card_row(
        "inherit-cwd",
        first,
        "Inherit Active Working Directory",
        "New tabs and splits open in the focused pane's live CWD (OSC 7)",
        settings.inherit_cwd,
        settings.inherit_cwd != defaults.inherit_cwd,
        bt,
        cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.inherit_cwd = !s.inherit_cwd, cx);
            cx.stop_propagation();
        }),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.inherit_cwd = AppSettings::default().inherit_cwd, cx);
            cx.stop_propagation();
        })),
    )
}

fn render_idle_timeout_row(
    first: bool,
    settings: &AppSettings,
    defaults: &AppSettings,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    slider_card_row(
        "idle-timeout",
        first,
        "Activity Idle Timeout",
        "Quiet duration before a Working pane returns to Idle",
        settings.idle_timeout_ms as f32,
        SLIDER_IDLE_TIMEOUT_MS,
        format!("{:.1} s", settings.idle_timeout_ms as f32 / 1000.0),
        settings.idle_timeout_ms != defaults.idle_timeout_ms,
        bt,
        cx,
        |this, val, cx| this.mutate_settings(|s| s.idle_timeout_ms = val.round() as u64, cx),
        |this, cx| {
            this.mutate_settings(
                |s| s.idle_timeout_ms = AppSettings::default().idle_timeout_ms,
                cx,
            )
        },
    )
}

fn render_default_shell_row(
    workspace: &WorkspaceView,
    first: bool,
    settings: &AppSettings,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let shell_focused = workspace
        .settings_shell_input
        .focus_handle(cx)
        .is_focused(window);
    let mut shell_chips: Vec<AnyElement> =
        Vec::with_capacity(workspace.detected_shells.len() + 1);
    shell_chips.push(
        shell_chip(
            "System Default ($SHELL)",
            None,
            settings.default_shell.is_none(),
            bt,
            cx,
        )
        .into_any_element(),
    );
    for path in &workspace.detected_shells {
        let active = settings.default_shell.as_deref() == Some(path.as_str());
        shell_chips.push(
            shell_chip(path.as_str(), Some(path.as_str()), active, bt, cx).into_any_element(),
        );
    }

    let shell_valid = settings.default_shell.is_none() || workspace.default_shell_valid;
    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(tern_text_input_box(
                    workspace.settings_shell_input.clone(),
                    shell_focused,
                    !shell_valid,
                    None,
                    bt,
                ))
                .child(
                    bt.button("Apply", ButtonStyle::Secondary, None)
                        .id("apply-shell-btn")
                        .h(px(30.0))
                        .px(px(12.0))
                        .text_style(TextStyle::Caption)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let val = this.settings_shell_input.read(cx).value().to_string();
                            this.mutate_settings(
                                |s| {
                                    let trimmed = val.trim();
                                    s.default_shell = if trimmed.is_empty() {
                                        None
                                    } else {
                                        Some(trimmed.to_string())
                                    };
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        })),
                ),
        )
        .child(div().flex().flex_wrap().gap(px(6.0)).children(shell_chips))
        .when(!shell_valid, |el| {
            el.child(bt.warning_strip(
                "Shell binary not found on disk (new panes will fall back to /bin/sh)",
            ))
        })
        .into_any_element();

    tern_stacked_row(
        "default-shell",
        first,
        "Default shell",
        "Executable launched in new terminal panes (empty uses $SHELL).",
        settings.default_shell.is_some(),
        Some(cx.listener(|this, _, _, cx| {
            this.mutate_settings(|s| s.default_shell = None, cx);
            this.settings_shell_input
                .update(cx, |input, cx| input.set_value("", cx));
            cx.stop_propagation();
        })),
        None,
        body,
        bt,
    )
}

fn shell_chip(
    label: &str,
    shell_path: Option<&str>,
    active: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let hover_bg = bt.surface_raised_hover;
    let label_owned = SharedString::from(label.to_string());
    let shell_path_owned = shell_path.map(str::to_string);
    div()
        .id(SharedString::from(format!("shell-chip-{label}")))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(BezelTheme::control_radius()))
        .bg(if active {
            bt.element_active
        } else {
            bt.surface
        })
        .border_1()
        .border_color(if active { bt.border_strong } else { bt.border })
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .font_family(bt.font_mono.clone())
        .text_style(TextStyle::Caption)
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { bt.text } else { bt.text_muted })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            let next_shell = shell_path_owned.clone();
            this.mutate_settings(|s| s.default_shell = next_shell.clone(), cx);
            this.settings_shell_input.update(cx, |input, cx| {
                input.set_value(next_shell.as_deref().unwrap_or(""), cx);
            });
            cx.stop_propagation();
        }))
        .child(label_owned)
}

fn render_session_storage_row(
    first: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let session_path_str = default_session_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Unavailable".to_string());
    let copy_path = session_path_str.clone();

    bt.card_row(first)
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .truncate()
                .font_family(bt.font_mono.clone())
                .text_style(TextStyle::Caption)
                .text_color(bt.text_muted)
                .child(session_path_str),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    bt.ghost("session-copy-path")
                        .h(px(26.0))
                        .px(px(8.0))
                        .gap(px(4.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::Copy)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .child("Copy Path"),
                )
                .child(
                    bt.button("Open File", ButtonStyle::Secondary, None)
                        .id("open-config-footer")
                        .h(px(26.0))
                        .px(px(9.0))
                        .text_style(TextStyle::Caption)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_session_config_file(cx);
                            cx.stop_propagation();
                        })),
                ),
        )
        .into_any_element()
}

fn render_diagnostics_row(
    workspace: &WorkspaceView,
    first: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let diag = workspace.settings_diagnostics.as_ref();
    let loading = workspace.settings_diagnostics_loading;
    let copy_text = diag.map(format_diagnostics_report);

    bt.card_row(first)
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(bt.row_icon(glyph::Cpu))
                        .child(bt.row_title("Live Process Memory & CPU")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(copy_text, |el, report| {
                            el.child(
                                bt.ghost("settings-copy-diagnostics")
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .gap(px(4.0))
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            report.clone(),
                                        ));
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        bicons::icon(glyph::Copy)
                                            .size(px(11.5))
                                            .text_color(bt.text_muted),
                                    )
                                    .child("Copy Diagnostics"),
                            )
                        })
                        .child(
                            bt.button(
                                if loading { "Sampling…" } else { "Refresh" },
                                ButtonStyle::Secondary,
                                None,
                            )
                            .id("settings-refresh-diagnostics")
                            .h(px(26.0))
                            .px(px(9.0))
                            .text_style(TextStyle::Caption)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_diagnostics(cx);
                                cx.stop_propagation();
                            })),
                        ),
                ),
        )
        .when_some(diag, |el, d| {
            let child_count = d.child_processes.len();
            let top_children: Vec<AnyElement> = d
                .child_processes
                .iter()
                .take(8)
                .map(|proc| {
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.surface)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_faint)
                                        .child(format!("#{}", proc.pid)),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(proc.command.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .flex_none()
                                .font_family(bt.font_mono.clone())
                                .text_style(TextStyle::Caption)
                                .child(
                                    div()
                                        .text_color(bt.text_muted)
                                        .child(format!("{:.1} MB", proc.rss_mb)),
                                )
                                .child(
                                    div()
                                        .text_color(bt.accent)
                                        .child(format!("{:.1}% CPU", proc.cpu_pct)),
                                ),
                        )
                        .into_any_element()
                })
                .collect();

            el.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(bt.badge_active(format!("App RSS: {:.1} MB", d.self_rss_mb)))
                    .child(bt.badge(format!("Tree Total: {:.1} MB", d.total_rss_mb)))
                    .child(bt.badge(format!("CPU: {:.1}%", d.self_cpu_pct)))
                    .child(bt.badge(format!("{child_count} child proc(s)"))),
            )
            .when(!top_children.is_empty(), |inner| {
                inner.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(top_children),
                )
            })
        })
        .when(diag.is_none(), |el| {
            el.child(
                div()
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("Collecting live process memory & CPU metrics…"),
            )
        })
        .into_any_element()
}

// =============================================================================
// Tern Card, Stepper, Segmented & Visual Preview Primitives
// =============================================================================

fn tern_section(
    label: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    bt: &BezelTheme,
) -> AnyElement {
    tern_section_with_header(label, None, rows, bt)
}

fn tern_section_with_header(
    label: impl Into<SharedString>,
    header_right: Option<AnyElement>,
    rows: Vec<AnyElement>,
    bt: &BezelTheme,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .px(px(2.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(label.into()),
                )
                .when_some(header_right, |el, right| el.child(right)),
        )
        .child(
            div()
                .w_full()
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .rounded(px(12.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(rows),
        )
        .into_any_element()
}

fn tern_row_text(
    id: &'static str,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    modified: bool,
    bt: &BezelTheme,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> gpui::Div {
    let hover_bg = bt.element_hover;
    let desc: SharedString = description.into();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(title.into()),
                )
                .when(modified, |el| match on_reset {
                    Some(reset_cb) => el.child(
                        div()
                            .id(SharedString::from(format!("tern-reset-{id}")))
                            .size(px(16.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::text("Modified — click to reset to default", window, cx)
                            })
                            .on_click(reset_cb)
                            .child(status_dot(bt.accent)),
                    ),
                    None => el.child(status_dot(bt.accent)),
                }),
        )
        .when(!desc.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(16.5))
                    .text_color(bt.text_muted)
                    .child(desc),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn tern_row(
    id: &'static str,
    first: bool,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    modified: bool,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
    right_control: AnyElement,
    bt: &BezelTheme,
) -> AnyElement {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(13.0))
        .when(!first, |el| el.border_t_1().border_color(bt.border_faint))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(tern_row_text(id, title, description, modified, bt, on_reset))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(right_control),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn tern_stacked_row(
    id: &'static str,
    first: bool,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    modified: bool,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
    header_right: Option<AnyElement>,
    body: AnyElement,
    bt: &BezelTheme,
) -> AnyElement {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(13.0))
        .when(!first, |el| el.border_t_1().border_color(bt.border_faint))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(tern_row_text(id, title, description, modified, bt, on_reset))
                .when_some(header_right, |el, right| {
                    el.child(div().flex_none().flex().items_center().gap(px(6.0)).child(right))
                }),
        )
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn tern_toggle_row(
    id: &'static str,
    first: bool,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    enabled: bool,
    modified: bool,
    bt: &BezelTheme,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> AnyElement {
    tern_row(
        id,
        first,
        title,
        description,
        modified,
        on_reset,
        bt.toggle(enabled)
            .id(SharedString::from(format!("tern-toggle-{id}")))
            .cursor_pointer()
            .on_click(on_toggle)
            .into_any_element(),
        bt,
    )
}

#[allow(clippy::too_many_arguments)]
fn tern_stepper(
    id: &'static str,
    value_label: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    on_dec: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    on_inc: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    bt: &BezelTheme,
) -> AnyElement {
    let hover_bg = bt.surface_raised_hover;
    let text_color = bt.text;
    div()
        .h(px(30.0))
        .rounded(px(8.0))
        .bg(bt.surface_raised)
        .border_1()
        .border_color(bt.border)
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            div()
                .id(SharedString::from(format!("tern-step-dec-{id}")))
                .w(px(28.0))
                .h_full()
                .border_r_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if can_dec { bt.text_muted } else { bt.text_faint })
                .when(can_dec, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(text_color))
                        .on_click(on_dec)
                })
                .when(!can_dec, |el| el.opacity(0.4))
                .child("−"),
        )
        .child(
            div()
                .min_w(px(86.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .font_family(bt.font_mono.clone())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text)
                .whitespace_nowrap()
                .child(value_label.into()),
        )
        .child(
            div()
                .id(SharedString::from(format!("tern-step-inc-{id}")))
                .w(px(28.0))
                .h_full()
                .border_l_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if can_inc { bt.text_muted } else { bt.text_faint })
                .when(can_inc, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(text_color))
                        .on_click(on_inc)
                })
                .when(!can_inc, |el| el.opacity(0.4))
                .child("+"),
        )
        .into_any_element()
}

fn tern_segmented<Label: Into<SharedString>>(
    id: &'static str,
    options: impl IntoIterator<Item = Label>,
    selected: usize,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    bt: &BezelTheme,
) -> AnyElement {
    let on_select = Rc::new(on_select);
    let hover_bg = bt.element_hover;
    let items: Vec<AnyElement> = options
        .into_iter()
        .enumerate()
        .map(|(idx, label)| {
            let active = idx == selected;
            let cb = on_select.clone();
            div()
                .id(SharedString::from(format!("tern-seg-{id}-{idx}")))
                .px(px(10.0))
                .py(px(4.5))
                .rounded(px(6.0))
                .border_1()
                .border_color(if active {
                    bt.border
                } else {
                    transparent_black()
                })
                .when(active, |el| el.bg(bt.surface_raised))
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .text_size(px(12.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { bt.text } else { bt.text_muted })
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    cb(&idx, window, cx);
                    cx.stop_propagation();
                })
                .child(label.into())
                .into_any_element()
        })
        .collect();

    div()
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(bt.bg.opacity(0.6))
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .items_center()
        .gap(px(2.0))
        .children(items)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn tern_preview_card(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    subtitle: Option<&'static str>,
    badge: Option<&'static str>,
    selected: bool,
    preview_el: AnyElement,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    bt: &BezelTheme,
) -> AnyElement {
    let hover_bg = bt.surface_raised_hover;
    let hover_border = bt.border_strong;
    let mini_term_bg = rgb_alpha(0x0D1117, 0xFF);
    div()
        .id(id.into())
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(if selected {
            bt.accent
        } else {
            bt.border_faint
        })
        .bg(if selected {
            bt.accent.opacity(0.09)
        } else {
            bt.surface_raised.opacity(0.45)
        })
        .when(!selected, |el| {
            el.hover(move |s| s.bg(hover_bg).border_color(hover_border))
        })
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .on_click(on_click)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .truncate()
                                .child(title.into()),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .truncate()
                                    .child(sub),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(badge, |el, b| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(999.0))
                                    .bg(bt.accent.opacity(0.14))
                                    .border_1()
                                    .border_color(bt.accent.opacity(0.28))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.accent)
                                    .child(b),
                            )
                        })
                        .when(selected, |el| {
                            el.child(
                                div()
                                    .size(px(18.0))
                                    .rounded_full()
                                    .bg(bt.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        bicons::icon(glyph::Check)
                                            .size(px(11.0))
                                            .text_color(bt.on_accent),
                                    ),
                            )
                        }),
                ),
        )
        .child(
            div()
                .w_full()
                .rounded(px(7.0))
                .bg(mini_term_bg)
                .border_1()
                .border_color(bt.border_faint.opacity(0.65))
                .px(px(10.0))
                .py(px(7.0))
                .font_family(bt.font_mono.clone())
                .text_size(px(11.5))
                .overflow_hidden()
                .child(preview_el),
        )
        .into_any_element()
}

fn tern_text_input_box(
    input: gpui::Entity<crate::components::text_input::TextInput>,
    focused: bool,
    invalid: bool,
    width: Option<Pixels>,
    bt: &BezelTheme,
) -> gpui::Div {
    let mut box_el = div()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(bt.input_bg)
        .border_1()
        .border_color(if invalid {
            bt.danger
        } else if focused {
            bt.ring
        } else {
            bt.border
        })
        .flex()
        .items_center()
        .child(input);
    if let Some(w) = width {
        box_el = box_el.w(w);
    } else {
        box_el = box_el.flex_1().min_w_0();
    }
    box_el
}

fn tern_grid(cols: usize, items: Vec<AnyElement>) -> AnyElement {
    let cols = cols.max(1);
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut iter = items.into_iter();
    loop {
        let mut row_items: Vec<AnyElement> = Vec::with_capacity(cols);
        for _ in 0..cols {
            if let Some(item) = iter.next() {
                row_items.push(div().flex_1().min_w_0().child(item).into_any_element());
            } else {
                break;
            }
        }
        if row_items.is_empty() {
            break;
        }
        while row_items.len() < cols {
            row_items.push(div().flex_1().min_w_0().into_any_element());
        }
        rows.push(
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(8.0))
                .children(row_items)
                .into_any_element(),
        );
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(rows)
        .into_any_element()
}

// =============================================================================
// Prompt Studio Palette & Mini-Terminal Preview Renderer
// =============================================================================

#[derive(Clone, Copy)]
struct PromptPalette {
    dir_bg: Hsla,
    dir_fg: Hsla,
    git_bg: Hsla,
    git_fg: Hsla,
    dur_bg: Hsla,
    dur_fg: Hsla,
    meta_bg: Hsla,
    meta_fg: Hsla,
    glyph_fg: Hsla,
    muted_fg: Hsla,
}

fn prompt_palette(scheme: PromptColorScheme) -> PromptPalette {
    match scheme {
        PromptColorScheme::Tern => PromptPalette {
            dir_bg: rgb_alpha(0x2563EB, 0xFF),
            dir_fg: rgb_alpha(0xF8FAFC, 0xFF),
            git_bg: rgb_alpha(0x16A34A, 0xFF),
            git_fg: rgb_alpha(0x052E16, 0xFF),
            dur_bg: rgb_alpha(0xD97706, 0xFF),
            dur_fg: rgb_alpha(0x1C1917, 0xFF),
            meta_bg: rgb_alpha(0x334155, 0xFF),
            meta_fg: rgb_alpha(0xCBD5E1, 0xFF),
            glyph_fg: rgb_alpha(0x38BDF8, 0xFF),
            muted_fg: rgb_alpha(0x64748B, 0xFF),
        },
        PromptColorScheme::Classic => PromptPalette {
            dir_bg: rgb_alpha(0x1E293B, 0xFF),
            dir_fg: rgb_alpha(0x60A5FA, 0xFF),
            git_bg: rgb_alpha(0x1F2937, 0xFF),
            git_fg: rgb_alpha(0x4ADE80, 0xFF),
            dur_bg: rgb_alpha(0x1F2937, 0xFF),
            dur_fg: rgb_alpha(0xFBBF24, 0xFF),
            meta_bg: rgb_alpha(0x1E293B, 0xFF),
            meta_fg: rgb_alpha(0x94A3B8, 0xFF),
            glyph_fg: rgb_alpha(0x4ADE80, 0xFF),
            muted_fg: rgb_alpha(0x64748B, 0xFF),
        },
        PromptColorScheme::Rainbow => PromptPalette {
            dir_bg: rgb_alpha(0x0284C7, 0xFF),
            dir_fg: rgb_alpha(0xFFFFFF, 0xFF),
            git_bg: rgb_alpha(0x65A30D, 0xFF),
            git_fg: rgb_alpha(0x0F172A, 0xFF),
            dur_bg: rgb_alpha(0xEA580C, 0xFF),
            dur_fg: rgb_alpha(0xFFFFFF, 0xFF),
            meta_bg: rgb_alpha(0x7C3AED, 0xFF),
            meta_fg: rgb_alpha(0xF5F3FF, 0xFF),
            glyph_fg: rgb_alpha(0x22C55E, 0xFF),
            muted_fg: rgb_alpha(0x94A3B8, 0xFF),
        },
        PromptColorScheme::Lean => PromptPalette {
            dir_bg: rgb_alpha(0x1E293B, 0xFF),
            dir_fg: rgb_alpha(0x38BDF8, 0xFF),
            git_bg: rgb_alpha(0x1E293B, 0xFF),
            git_fg: rgb_alpha(0x94A3B8, 0xFF),
            dur_bg: rgb_alpha(0x1E293B, 0xFF),
            dur_fg: rgb_alpha(0xEAB308, 0xFF),
            meta_bg: rgb_alpha(0x1E293B, 0xFF),
            meta_fg: rgb_alpha(0x64748B, 0xFF),
            glyph_fg: rgb_alpha(0xA855F7, 0xFF),
            muted_fg: rgb_alpha(0x64748B, 0xFF),
        },
        PromptColorScheme::Pure => PromptPalette {
            dir_bg: rgb_alpha(0x1E293B, 0xFF),
            dir_fg: rgb_alpha(0x3B82F6, 0xFF),
            git_bg: rgb_alpha(0x1E293B, 0xFF),
            git_fg: rgb_alpha(0x6B7280, 0xFF),
            dur_bg: rgb_alpha(0x1E293B, 0xFF),
            dur_fg: rgb_alpha(0xF59E0B, 0xFF),
            meta_bg: rgb_alpha(0x1E293B, 0xFF),
            meta_fg: rgb_alpha(0x9CA3AF, 0xFF),
            glyph_fg: rgb_alpha(0xEC4899, 0xFF),
            muted_fg: rgb_alpha(0x6B7280, 0xFF),
        },
        PromptColorScheme::Starship => PromptPalette {
            dir_bg: rgb_alpha(0x1E293B, 0xFF),
            dir_fg: rgb_alpha(0x22D3EE, 0xFF),
            git_bg: rgb_alpha(0x1E293B, 0xFF),
            git_fg: rgb_alpha(0xC084FC, 0xFF),
            dur_bg: rgb_alpha(0x1E293B, 0xFF),
            dur_fg: rgb_alpha(0xFACC15, 0xFF),
            meta_bg: rgb_alpha(0x1E293B, 0xFF),
            meta_fg: rgb_alpha(0x4ADE80, 0xFF),
            glyph_fg: rgb_alpha(0x4ADE80, 0xFF),
            muted_fg: rgb_alpha(0x64748B, 0xFF),
        },
        PromptColorScheme::Agnoster => PromptPalette {
            dir_bg: rgb_alpha(0x1D4ED8, 0xFF),
            dir_fg: rgb_alpha(0xF8FAFC, 0xFF),
            git_bg: rgb_alpha(0xEAB308, 0xFF),
            git_fg: rgb_alpha(0x0F172A, 0xFF),
            dur_bg: rgb_alpha(0x475569, 0xFF),
            dur_fg: rgb_alpha(0xF8FAFC, 0xFF),
            meta_bg: rgb_alpha(0x334155, 0xFF),
            meta_fg: rgb_alpha(0xE2E8F0, 0xFF),
            glyph_fg: rgb_alpha(0xF8FAFC, 0xFF),
            muted_fg: rgb_alpha(0x94A3B8, 0xFF),
        },
        PromptColorScheme::Catppuccin => PromptPalette {
            dir_bg: rgb_alpha(0xF38BA8, 0xFF),
            dir_fg: rgb_alpha(0x11111B, 0xFF),
            git_bg: rgb_alpha(0xFAB387, 0xFF),
            git_fg: rgb_alpha(0x11111B, 0xFF),
            dur_bg: rgb_alpha(0xA6E3A1, 0xFF),
            dur_fg: rgb_alpha(0x11111B, 0xFF),
            meta_bg: rgb_alpha(0x89B4FA, 0xFF),
            meta_fg: rgb_alpha(0x11111B, 0xFF),
            glyph_fg: rgb_alpha(0xCBA6F7, 0xFF),
            muted_fg: rgb_alpha(0x7F849C, 0xFF),
        },
        PromptColorScheme::Gruvbox => PromptPalette {
            dir_bg: rgb_alpha(0xD65D0E, 0xFF),
            dir_fg: rgb_alpha(0xFBF1C7, 0xFF),
            git_bg: rgb_alpha(0xD79921, 0xFF),
            git_fg: rgb_alpha(0x282828, 0xFF),
            dur_bg: rgb_alpha(0x689D6A, 0xFF),
            dur_fg: rgb_alpha(0xFBF1C7, 0xFF),
            meta_bg: rgb_alpha(0x458588, 0xFF),
            meta_fg: rgb_alpha(0xFBF1C7, 0xFF),
            glyph_fg: rgb_alpha(0xB8BB26, 0xFF),
            muted_fg: rgb_alpha(0x928374, 0xFF),
        },
        PromptColorScheme::Pastel => PromptPalette {
            dir_bg: rgb_alpha(0x93C5FD, 0xFF),
            dir_fg: rgb_alpha(0x0F172A, 0xFF),
            git_bg: rgb_alpha(0xFBCFE8, 0xFF),
            git_fg: rgb_alpha(0x0F172A, 0xFF),
            dur_bg: rgb_alpha(0xFDE68A, 0xFF),
            dur_fg: rgb_alpha(0x0F172A, 0xFF),
            meta_bg: rgb_alpha(0xC4B5FD, 0xFF),
            meta_fg: rgb_alpha(0x0F172A, 0xFF),
            glyph_fg: rgb_alpha(0xA7F3D0, 0xFF),
            muted_fg: rgb_alpha(0x94A3B8, 0xFF),
        },
        PromptColorScheme::TokyoNight => PromptPalette {
            dir_bg: rgb_alpha(0x3D59A1, 0xFF),
            dir_fg: rgb_alpha(0xC0CAF5, 0xFF),
            git_bg: rgb_alpha(0x2AC3DE, 0xFF),
            git_fg: rgb_alpha(0x15161E, 0xFF),
            dur_bg: rgb_alpha(0xBB9AF7, 0xFF),
            dur_fg: rgb_alpha(0x15161E, 0xFF),
            meta_bg: rgb_alpha(0x24283B, 0xFF),
            meta_fg: rgb_alpha(0x7AA2F7, 0xFF),
            glyph_fg: rgb_alpha(0x7DCFFF, 0xFF),
            muted_fg: rgb_alpha(0x565F89, 0xFF),
        },
        PromptColorScheme::Nord => PromptPalette {
            dir_bg: rgb_alpha(0x5E81AC, 0xFF),
            dir_fg: rgb_alpha(0xECEFF4, 0xFF),
            git_bg: rgb_alpha(0x88C0D0, 0xFF),
            git_fg: rgb_alpha(0x2E3440, 0xFF),
            dur_bg: rgb_alpha(0xA3BE8C, 0xFF),
            dur_fg: rgb_alpha(0x2E3440, 0xFF),
            meta_bg: rgb_alpha(0x434C5E, 0xFF),
            meta_fg: rgb_alpha(0xD8DEE9, 0xFF),
            glyph_fg: rgb_alpha(0x88C0D0, 0xFF),
            muted_fg: rgb_alpha(0x616E88, 0xFF),
        },
        PromptColorScheme::Dracula => PromptPalette {
            dir_bg: rgb_alpha(0xBD93F9, 0xFF),
            dir_fg: rgb_alpha(0x282A36, 0xFF),
            git_bg: rgb_alpha(0xFF79C6, 0xFF),
            git_fg: rgb_alpha(0x282A36, 0xFF),
            dur_bg: rgb_alpha(0x50FA7B, 0xFF),
            dur_fg: rgb_alpha(0x282A36, 0xFF),
            meta_bg: rgb_alpha(0x44475A, 0xFF),
            meta_fg: rgb_alpha(0xF8F8F2, 0xFF),
            glyph_fg: rgb_alpha(0x50FA7B, 0xFF),
            muted_fg: rgb_alpha(0x6272A4, 0xFF),
        },
        PromptColorScheme::Monochrome => PromptPalette {
            dir_bg: rgb_alpha(0x3F3F46, 0xFF),
            dir_fg: rgb_alpha(0xFAFAFA, 0xFF),
            git_bg: rgb_alpha(0x27272A, 0xFF),
            git_fg: rgb_alpha(0xD4D4D8, 0xFF),
            dur_bg: rgb_alpha(0x27272A, 0xFF),
            dur_fg: rgb_alpha(0xA1A1AA, 0xFF),
            meta_bg: rgb_alpha(0x18181B, 0xFF),
            meta_fg: rgb_alpha(0xA1A1AA, 0xFF),
            glyph_fg: rgb_alpha(0xE4E4E7, 0xFF),
            muted_fg: rgb_alpha(0x71717A, 0xFF),
        },
    }
}

fn sample_directory_text(style: PromptDirectoryStyle, icons: bool) -> &'static str {
    match (style, icons) {
        (PromptDirectoryStyle::FullPath, true) => "📁 ~/work/term-emu/crates/app",
        (PromptDirectoryStyle::FullPath, false) => "~/work/term-emu/crates/app",
        (PromptDirectoryStyle::FromRepo, true) => "📁 term-emu/crates/app",
        (PromptDirectoryStyle::FromRepo, false) => "term-emu/crates/app",
        (PromptDirectoryStyle::LastThree, true) => "📁 term-emu/crates/app",
        (PromptDirectoryStyle::LastThree, false) => "…/term-emu/crates/app",
        (PromptDirectoryStyle::LastOnly, true) => "📁 app",
        (PromptDirectoryStyle::LastOnly, false) => "app",
    }
}

fn sample_git_text(style: PromptGitStyle, icons: bool) -> &'static str {
    match (style, icons) {
        (PromptGitStyle::Counts, true) => "⎇ main +2 !1 ?3",
        (PromptGitStyle::Counts, false) => "main +2 !1 ?3",
        (PromptGitStyle::Symbols, true) => "⎇ main *+?",
        (PromptGitStyle::Symbols, false) => "main *+?",
        (PromptGitStyle::Compact, true) => "⎇ main*",
        (PromptGitStyle::Compact, false) => "main*",
        (PromptGitStyle::BranchOnly, true) => "⎇ main",
        (PromptGitStyle::BranchOnly, false) => "main",
        (PromptGitStyle::GitParen, _) => "git:(main) ✗",
    }
}

fn sample_clock_text(style: PromptClockStyle) -> &'static str {
    match style {
        PromptClockStyle::Hour24 => "14:32",
        PromptClockStyle::Hour24WithSeconds => "14:32:08",
        PromptClockStyle::Hour12 => "2:32 PM",
    }
}

fn sample_segment_text(seg: PromptSegment, spec: PromptStyleSpec) -> &'static str {
    match seg {
        PromptSegment::OsIcon => {
            if spec.icons {
                "⌘"
            } else {
                "mac"
            }
        }
        PromptSegment::Directory => sample_directory_text(spec.directory_style, spec.icons),
        PromptSegment::Git => sample_git_text(spec.git_style, spec.icons),
        PromptSegment::CommandDuration => "1.4s",
        PromptSegment::NodeVersion => {
            if spec.icons {
                "⬢ v22"
            } else {
                "node 22"
            }
        }
        PromptSegment::RustVersion => {
            if spec.icons {
                "⚙ 1.85"
            } else {
                "rust 1.85"
            }
        }
        PromptSegment::PythonVenv => "(venv)",
        PromptSegment::Context => "justin@mac",
        PromptSegment::ExitStatus => "✓ 0",
        PromptSegment::Clock => sample_clock_text(spec.clock_style),
        PromptSegment::Host => "studio",
        PromptSegment::Shell => "zsh",
    }
}

fn render_prompt_mini_preview(
    spec: PromptStyleSpec,
    custom_glyph: &str,
    left_segments: &[PromptSegment],
    right_segments: &[PromptSegment],
    show_blank_line: bool,
) -> AnyElement {
    let pal = prompt_palette(spec.colors);
    let glyph_str = if custom_glyph.trim().is_empty() {
        "❯"
    } else {
        custom_glyph.trim()
    };
    let is_blocks = spec.fill == PromptFill::Blocks;
    let sep_text = match spec.separators {
        PromptSeparator::Space => "",
        PromptSeparator::Words => "on",
        PromptSeparator::Dot => "·",
        PromptSeparator::Bar => "│",
    };
    let seg_radius = match spec.shape {
        PromptShape::Rounded => px(4.0),
        PromptShape::Pill => px(999.0),
        PromptShape::Chips => px(5.0),
        PromptShape::Square | PromptShape::Arrow | PromptShape::Slanted | PromptShape::Fade => {
            px(2.0)
        }
    };
    let has_vector_cap = matches!(
        spec.shape,
        PromptShape::Arrow | PromptShape::Slanted | PromptShape::Fade
    );
    let preview_chip_h = px(17.0);

    let render_seg = |seg: PromptSegment, idx: usize, is_right: bool| -> AnyElement {
        let text = sample_segment_text(seg, spec);
        let (bg, fg) = match seg {
            PromptSegment::Directory | PromptSegment::OsIcon => (pal.dir_bg, pal.dir_fg),
            PromptSegment::Git => (pal.git_bg, pal.git_fg),
            PromptSegment::CommandDuration | PromptSegment::ExitStatus => (pal.dur_bg, pal.dur_fg),
            _ => (pal.meta_bg, pal.meta_fg),
        };
        let chip_bg = if spec.shape == PromptShape::Fade {
            bg.opacity(0.72)
        } else {
            bg
        };
        let text_color = if is_blocks {
            fg
        } else if seg == PromptSegment::Directory || seg == PromptSegment::OsIcon {
            pal.dir_fg
        } else if seg == PromptSegment::Git {
            pal.git_fg
        } else if seg == PromptSegment::CommandDuration || seg == PromptSegment::ExitStatus {
            pal.dur_fg
        } else {
            pal.meta_fg
        };

        let chip = if is_blocks {
            let mut block = div()
                .h(preview_chip_h)
                .px(px(6.0))
                .flex()
                .items_center()
                .bg(chip_bg)
                .when(spec.shape == PromptShape::Chips, |el| {
                    el.border_1().border_color(fg.opacity(0.22))
                })
                .text_color(text_color)
                .whitespace_nowrap()
                .child(text);
            block = if has_vector_cap {
                if is_right {
                    block.rounded_r(px(3.0))
                } else {
                    block.rounded_l(px(3.0))
                }
            } else {
                block.rounded(seg_radius)
            };
            block.into_any_element()
        } else {
            div()
                .text_color(text_color)
                .whitespace_nowrap()
                .child(text)
                .into_any_element()
        };

        let block_with_cap = div()
            .flex_none()
            .flex()
            .items_center()
            .when(is_blocks && is_right, |el| {
                el.when_some(
                    crate::components::prompt_bar::render_prompt_cap(
                        spec.shape,
                        true,
                        chip_bg,
                        preview_chip_h,
                    ),
                    |inner, cap| inner.child(cap),
                )
            })
            .child(chip)
            .when(is_blocks && !is_right, |el| {
                el.when_some(
                    crate::components::prompt_bar::render_prompt_cap(
                        spec.shape,
                        false,
                        chip_bg,
                        preview_chip_h,
                    ),
                    |inner, cap| inner.child(cap),
                )
            });

        div()
            .flex()
            .items_center()
            .gap(px(if is_blocks && spec.shape != PromptShape::Chips {
                0.0
            } else {
                5.0
            }))
            .when(idx > 0 && !is_blocks && !sep_text.is_empty(), |el| {
                let s = if spec.separators == PromptSeparator::Words && is_right {
                    "at"
                } else {
                    sep_text
                };
                el.child(div().text_color(pal.muted_fg).child(s))
            })
            .child(block_with_cap)
            .into_any_element()
    };

    let left_els: Vec<AnyElement> = left_segments
        .iter()
        .copied()
        .enumerate()
        .map(|(i, s)| render_seg(s, i, false))
        .collect();
    let right_els: Vec<AnyElement> = right_segments
        .iter()
        .copied()
        .enumerate()
        .map(|(i, s)| render_seg(s, i, true))
        .collect();

    let (top_prefix, bot_prefix) = match spec.frame {
        PromptFrame::None => (None, None),
        PromptFrame::Rounded => (Some("╭─"), Some("╰─")),
        PromptFrame::Square => (Some("┌─"), Some("└─")),
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .when(show_blank_line, |el| {
            el.child(
                div()
                    .text_size(px(10.0))
                    .text_color(pal.muted_fg.opacity(0.55))
                    .child("last command output…"),
            )
            .child(div().h(px(4.0)))
        })
        // Top prompt status line
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(if is_blocks { 3.0 } else { 6.0 }))
                        .when_some(top_prefix, |el, p| {
                            el.child(div().text_color(pal.muted_fg).child(p))
                        })
                        .children(left_els),
                )
                .when(!right_els.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(if is_blocks { 3.0 } else { 6.0 }))
                            .children(right_els),
                    )
                }),
        )
        // Input prompt glyph + cursor block
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(bot_prefix, |el, p| {
                    el.child(div().text_color(pal.muted_fg).child(p))
                })
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(pal.glyph_fg)
                        .child(glyph_str.to_string()),
                )
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(12.0))
                        .rounded(px(1.5))
                        .bg(pal.glyph_fg.opacity(0.85)),
                ),
        )
        .into_any_element()
}

// =============================================================================
// Pure Stepper Math Helpers (Headlessly Tested)
// =============================================================================

pub fn step_scroll_speed_percent(current: u16, delta: i32) -> u16 {
    (current as i32 + delta).clamp(25, 300) as u16
}

pub fn step_scrollback_lines(current: usize, increase: bool) -> usize {
    const STOPS: &[usize] = &[
        500, 1_000, 2_000, 5_000, 10_000, 15_000, 20_000, 25_000, 30_000, 40_000, 50_000, 75_000,
        100_000, 150_000, 200_000, 250_000, 300_000, 400_000, 500_000,
    ];
    if increase {
        STOPS
            .iter()
            .copied()
            .find(|&s| s > current)
            .unwrap_or(500_000)
    } else {
        STOPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < current)
            .unwrap_or(500)
    }
}

pub fn step_fold_output_lines(current: usize, increase: bool) -> usize {
    const STOPS: &[usize] = &[
        0, 200, 500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000,
    ];
    if increase {
        STOPS
            .iter()
            .copied()
            .find(|&s| s > current)
            .unwrap_or(500_000)
    } else {
        STOPS.iter().rev().copied().find(|&s| s < current).unwrap_or(0)
    }
}

pub fn format_fold_output_lines(lines: usize) -> String {
    if lines == 0 {
        "Never".to_string()
    } else {
        format!("{} lines", format_with_commas(lines as u64))
    }
}

pub fn step_f32_clamped(current: f32, delta: f32, min: f32, max: f32) -> f32 {
    (current + delta).round().clamp(min, max)
}

// =============================================================================
// Reusable Bezel Card Row & Interactive Slider Primitives
// =============================================================================

fn row_label(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    modified: bool,
    bt: &BezelTheme,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> gpui::Div {
    let hover_bg = bt.element_hover;
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(bt.row_title(title))
                .when(modified, |el| match on_reset {
                    Some(reset_cb) => el.child(
                        div()
                            .id(SharedString::from(format!("reset-dot-{id}")))
                            .size(px(16.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::text("Modified — click to reset to default", window, cx)
                            })
                            .on_click(reset_cb)
                            .child(status_dot(bt.accent)),
                    ),
                    None => el.child(status_dot(bt.accent)),
                }),
        )
        .child(
            div()
                .text_style(TextStyle::Callout)
                .text_color(bt.text_muted)
                .child(description),
        )
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn color_adjustment_slider_row(
    id: &'static str,
    first: bool,
    title: &'static str,
    icon_bytes: &'static [u8],
    value: f32,
    spec: SliderSpec,
    formatted: String,
    modified: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
    on_change: impl Fn(&mut WorkspaceView, f32, &mut Context<WorkspaceView>) + Copy + 'static,
    on_reset: impl Fn(&mut WorkspaceView, &mut Context<WorkspaceView>) + Copy + 'static,
) -> AnyElement {
    let fraction = spec.fraction_for(value);
    let slider_id: ElementId = SharedString::from(format!("settings-color-slider-{id}")).into();
    let drag_id = slider_id.clone();
    let move_id = slider_id.clone();

    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let prepaint_bounds = track_bounds.clone();
    let click_bounds = track_bounds;

    bt.card_row(first)
        .flex_col()
        .items_stretch()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(title),
                        )
                        .when(modified, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("color-reset-{id}")))
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(99.0))
                                    .bg(bt.accent)
                                    .cursor_pointer()
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Click to reset to default", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        on_reset(this, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if modified { bt.text } else { bt.text_muted })
                        .child(formatted),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(bt.text_faint),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            bt.slider(fraction)
                                .id(slider_id)
                                .child(
                                    canvas(
                                        move |bounds, _, _| prepaint_bounds.set(bounds),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        let b = click_bounds.get();
                                        if b.size.width > px(0.0) {
                                            let frac =
                                                ((event.position.x - b.left()) / b.size.width)
                                                    .clamp(0.0, 1.0);
                                            let next = spec.value_for_fraction(frac);
                                            on_change(this, next, cx);
                                        }
                                    }),
                                )
                                .on_drag(SliderDrag(drag_id), |_, _, _, cx| {
                                    cx.new(|_| gpui::Empty)
                                })
                                .on_drag_move(cx.listener(
                                    move |this, event: &DragMoveEvent<SliderDrag>, _, cx| {
                                        let Some(frac) =
                                            slider_fraction(event, move_id.clone(), cx)
                                        else {
                                            return;
                                        };
                                        let next = spec.value_for_fraction(frac);
                                        on_change(this, next, cx);
                                    },
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(2.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .children((0..9).map(|i| {
                                    div()
                                        .w(px(if i == 4 { 3.0 } else { 2.0 }))
                                        .h(px(if i == 4 { 3.0 } else { 2.0 }))
                                        .rounded(px(99.0))
                                        .bg(if i == 4 {
                                            bt.text_muted.opacity(0.6)
                                        } else {
                                            bt.text_faint.opacity(0.38)
                                        })
                                })),
                        ),
                )
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(14.5))
                        .flex_none()
                        .text_color(bt.text_muted),
                ),
        )
        .into_any_element()
}

fn slider_card_row(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    value: f32,
    spec: SliderSpec,
    formatted: String,
    modified: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
    on_change: impl Fn(&mut WorkspaceView, f32, &mut Context<WorkspaceView>) + Copy + 'static,
    on_reset: impl Fn(&mut WorkspaceView, &mut Context<WorkspaceView>) + Copy + 'static,
) -> AnyElement {
    let fraction = spec.fraction_for(value);
    let slider_id: ElementId = SharedString::from(format!("settings-slider-{id}")).into();
    let drag_id = slider_id.clone();
    let move_id = slider_id.clone();

    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let prepaint_bounds = track_bounds.clone();
    let click_bounds = track_bounds;

    bt.card_row(first)
        .justify_between()
        .child(row_label(
            id,
            title,
            description,
            modified,
            bt,
            Some(cx.listener(move |this, _, _, cx| {
                on_reset(this, cx);
                cx.stop_propagation();
            })),
        ))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div().w(px(148.0)).child(
                        bt.slider(fraction)
                            .id(slider_id)
                            .child(
                                canvas(
                                    move |bounds, _, _| prepaint_bounds.set(bounds),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    let b = click_bounds.get();
                                    if b.size.width > px(0.0) {
                                        let frac = ((event.position.x - b.left()) / b.size.width)
                                            .clamp(0.0, 1.0);
                                        let next = spec.value_for_fraction(frac);
                                        on_change(this, next, cx);
                                    }
                                }),
                            )
                            .on_drag(SliderDrag(drag_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
                            .on_drag_move(cx.listener(
                                move |this, event: &DragMoveEvent<SliderDrag>, _, cx| {
                                    let Some(frac) = slider_fraction(event, move_id.clone(), cx)
                                    else {
                                        return;
                                    };
                                    let next = spec.value_for_fraction(frac);
                                    on_change(this, next, cx);
                                },
                            )),
                    ),
                )
                .child(
                    div()
                        .min_w(px(64.0))
                        .whitespace_nowrap()
                        .text_right()
                        .font_family(bt.font_mono.clone())
                        .text_style(TextStyle::Callout)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if modified { bt.text } else { bt.text_muted })
                        .child(formatted),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn toggle_card_row(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    enabled: bool,
    modified: bool,
    bt: &BezelTheme,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> AnyElement {
    bt.card_row(first)
        .justify_between()
        .child(row_label(id, title, description, modified, bt, on_reset))
        .child(
            bt.toggle(enabled)
                .id(SharedString::from(format!("studio-toggle-{id}")))
                .cursor_pointer()
                .on_click(on_toggle),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn segmented_card_row<Label: Into<SharedString>>(
    id: &'static str,
    first: bool,
    title: &'static str,
    description: &'static str,
    modified: bool,
    segments: impl IntoIterator<Item = Label>,
    selected: usize,
    bt: &BezelTheme,
    on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    on_reset: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> AnyElement {
    bt.card_row(first)
        .flex_wrap()
        .justify_between()
        .gap_x(px(12.0))
        .gap_y(px(8.0))
        .child(row_label(id, title, description, modified, bt, on_reset).min_w(px(180.0)))
        .child(div().flex_none().child(bt.segmented(
            SharedString::from(format!("studio-seg-{id}")),
            segments,
            selected,
            on_pick,
        )))
        .into_any_element()
}

// =============================================================================
// Local-State GPUI Helpers (Collapsible Disclosure & Expandable Skills List)
// =============================================================================

#[allow(dead_code)]
#[derive(IntoElement)]
struct CollapsibleDisclosure {
    id: SharedString,
    title: SharedString,
    subtitle: Option<SharedString>,
    force_open: bool,
    body: AnyElement,
}

impl RenderOnce for CollapsibleDisclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let state = window.use_keyed_state(
            SharedString::from(format!("{}-expanded", self.id)),
            cx,
            |_, _| false,
        );
        let expanded = self.force_open || *state.read(cx);
        let hover_bg = bt.element_hover;

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        bt.collapsible_header(self.title, expanded)
                            .id(self.id)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_, window, cx| {
                                state.update(cx, |open, cx| {
                                    *open = !*open;
                                    cx.notify();
                                });
                                window.refresh();
                                cx.stop_propagation();
                            }),
                    )
                    .when_some(self.subtitle, |el, sub| {
                        el.child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(sub),
                        )
                    }),
            )
            .when(expanded, |el| el.child(self.body))
    }
}

#[derive(IntoElement)]
struct ExpandableSkillList {
    id: SharedString,
    rows: Vec<AnyElement>,
    cap: usize,
}

impl RenderOnce for ExpandableSkillList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let state = window.use_keyed_state(
            SharedString::from(format!("{}-show-all", self.id)),
            cx,
            |_, _| false,
        );
        let show_all = *state.read(cx);
        let total = self.rows.len();
        let truncated = !show_all && total > self.cap;
        let visible_rows: Vec<AnyElement> = if truncated {
            self.rows.into_iter().take(self.cap).collect()
        } else {
            self.rows
        };
        let hidden = total.saturating_sub(visible_rows.len());

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(bt.group_box().children(visible_rows))
            .when(truncated, |el| {
                el.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(4.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .child(format!(
                                    "Showing {} of {total} skills ({hidden} more on disk)",
                                    self.cap
                                )),
                        )
                        .child(
                            bt.button(format!("Show All ({total})"), ButtonStyle::Secondary, None)
                                .id(SharedString::from(format!("{}-expand-btn", self.id)))
                                .h(px(24.0))
                                .px(px(9.0))
                                .text_style(TextStyle::Caption)
                                .on_click(move |_, window, cx| {
                                    state.update(cx, |all, cx| {
                                        *all = true;
                                        cx.notify();
                                    });
                                    window.refresh();
                                    cx.stop_propagation();
                                }),
                        ),
                )
            })
    }
}

// =============================================================================
// Pure Domain Helpers (Tested Headlessly)
// =============================================================================

fn row_category(row_id: SettingRowId) -> SettingsCategory {
    SETTING_SEARCH_INDEX
        .iter()
        .find(|entry| entry.id == row_id)
        .map(|entry| entry.category)
        .unwrap_or(SettingsCategory::Appearance)
}

/// Resolves a keydown event into a target [`SettingsCategory`] (`⌘1..9` or `↑`/`↓`).
pub fn category_for_key_event(
    key: &str,
    platform: bool,
    shift: bool,
    alt: bool,
    control: bool,
    active: SettingsCategory,
    allow_arrows: bool,
) -> Option<SettingsCategory> {
    if platform && !shift && !alt && !control {
        let idx = match key {
            "1" => Some(0),
            "2" => Some(1),
            "3" => Some(2),
            "4" => Some(3),
            "5" => Some(4),
            "6" => Some(5),
            "7" => Some(6),
            "8" => Some(7),
            "9" => Some(8),
            _ => None,
        }?;
        return SettingsCategory::SHORTCUT_CATEGORIES.get(idx).copied();
    }
    if allow_arrows && !platform && !shift && !alt && !control {
        let direction = match key {
            "up" => -1,
            "down" => 1,
            _ => return None,
        };
        let current = SettingsCategory::sidebar_categories().position(|cat| cat == active)?;
        let len = SettingsCategory::sidebar_categories().count();
        let next = (current as isize + direction).rem_euclid(len as isize) as usize;
        return SettingsCategory::sidebar_categories().nth(next);
    }
    None
}

/// Multi-token case-insensitive matcher over a title + keyword corpus.
pub fn matches_query_tokens(query: &str, haystack: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let hay_lower = haystack.to_lowercase();
    trimmed
        .split_whitespace()
        .all(|token| hay_lower.contains(&token.to_lowercase()))
}

/// Returns individual [`SettingRowId`]s matching `query` at row granularity.
pub fn matching_setting_rows(query: &str) -> Vec<SettingRowId> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    SETTING_SEARCH_INDEX
        .iter()
        .filter(|entry| {
            let combined = format!("{} {}", entry.title, entry.keywords);
            matches_query_tokens(trimmed, &combined)
        })
        .map(|entry| entry.id)
        .collect()
}

/// Returns discovered agent config files matching `query` across label, path, scope, and summary.
pub fn matching_agent_configs<'a>(
    entries: &'a [DiscoveredAgentConfig],
    query: &str,
) -> Vec<&'a DiscoveredAgentConfig> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|entry| {
            let scope = match entry.scope {
                AgentConfigScope::Global => "global",
                AgentConfigScope::Project => "project",
            };
            matches_query_tokens(
                trimmed,
                &format!(
                    "agent config {} {} {} {}",
                    entry.label,
                    entry.path.display(),
                    scope,
                    entry.summary
                ),
            )
        })
        .collect()
}

/// Returns terminal ANSI theme packs matching `query` (or all packs on generic palette terms).
pub fn matching_theme_packs(query: &str) -> Vec<&'static ColorThemePack> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let generic = matches_query_tokens(
        trimmed,
        "terminal color scheme ansi palette theme pack",
    );
    BUILTIN_THEMES
        .iter()
        .filter(|pack| {
            generic
                || matches_query_tokens(
                    trimmed,
                    &format!("{} {} {} ansi palette theme", pack.name, pack.id, pack.subtitle),
                )
        })
        .collect()
}

/// Returns MCP server entries matching `query` across name, source, transport, and scope.
pub fn matching_mcp_servers<'a>(
    servers: &'a [McpServerEntry],
    query: &str,
) -> Vec<&'a McpServerEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    servers
        .iter()
        .filter(|server| {
            let endpoint = match &server.transport {
                McpTransport::Stdio { command, args } => {
                    format!("stdio {command} {}", args.join(" "))
                }
                McpTransport::Http { url } => format!("http {url}"),
            };
            matches_query_tokens(
                trimmed,
                &format!(
                    "mcp server {} {} {} {}",
                    server.name,
                    server.source,
                    server.scope.label(),
                    endpoint
                ),
            )
        })
        .collect()
}

/// Returns skill entries matching `query` across name, description, source directory, and scope.
pub fn matching_skills<'a>(skills: &'a [SkillEntry], query: &str) -> Vec<&'a SkillEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    skills
        .iter()
        .filter(|skill| {
            matches_query_tokens(
                trimmed,
                &format!(
                    "skill {} {} {} {}",
                    skill.name,
                    skill.description,
                    skill.source_dir,
                    skill.scope.label()
                ),
            )
        })
        .collect()
}

fn all_keybinding_docs() -> Vec<&'static KeybindingDoc> {
    KEYBINDING_DOCS.iter().collect()
}

/// Returns keyboard shortcut docs matching `query` by action label, group, or keycap string.
pub fn matching_shortcuts(query: &str) -> Vec<&'static KeybindingDoc> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    all_keybinding_docs()
        .into_iter()
        .filter(|doc| {
            matches_query_tokens(
                trimmed,
                &format!("shortcut keybinding {} {} {}", doc.label, doc.group, doc.shortcut),
            )
        })
        .collect()
}

/// Resolves an MCP server's display `source` string into a concrete on-disk path.
pub fn resolve_mcp_source_path(
    source: &str,
    project_root: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return home_dir.map(|home| home.join(rest));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    project_root.map(|root| root.join(path))
}

fn format_mcp_skills_diagnostics(
    servers: &[McpServerEntry],
    skills: &[SkillEntry],
) -> String {
    let mut lines = vec![format!(
        "term-emu MCP & Skills Diagnostics — {} MCP server(s), {} skill(s)",
        servers.len(),
        skills.len()
    )];
    for server in servers {
        let status = if server.enabled { "enabled" } else { "disabled" };
        let transport = match &server.transport {
            McpTransport::Stdio { command, args } => {
                if args.is_empty() {
                    format!("stdio:{command}")
                } else {
                    format!("stdio:{command} {}", args.join(" "))
                }
            }
            McpTransport::Http { url } => format!("http:{url}"),
        };
        lines.push(format!(
            "  [MCP {}] {} ({}) — {} [{}]",
            server.scope.label(),
            server.name,
            status,
            transport,
            server.source
        ));
    }
    for skill in skills.iter().take(40) {
        lines.push(format!(
            "  [Skill {}] {} — {}",
            skill.scope.label(),
            skill.name,
            skill.path.display()
        ));
    }
    if skills.len() > 40 {
        lines.push(format!("  … and {} more skill(s)", skills.len() - 40));
    }
    lines.join("\n")
}

fn format_diagnostics_report(diag: &WorkspaceDiagnostics) -> String {
    let mut lines = vec![format!(
        "term-emu Diagnostics — App RSS: {:.1} MB | Tree Total: {:.1} MB | CPU: {:.1}% | Child Processes: {}",
        diag.self_rss_mb,
        diag.total_rss_mb,
        diag.self_cpu_pct,
        diag.child_processes.len()
    )];
    for proc in diag.child_processes.iter().take(16) {
        lines.push(format!(
            "  #{}  {:.1} MB  {:.1}% CPU  {}",
            proc.pid, proc.rss_mb, proc.cpu_pct, proc.command
        ));
    }
    lines.join("\n")
}

fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_opacity_preserves_every_slider_step() {
        let mut settings = AppSettings::default();
        for percent in 0..=100 {
            let fraction = percent as f32 / 100.0;
            settings.pane_opacity = SLIDER_PANE_OPACITY.value_for_fraction(fraction);
            settings.clamp();
            assert!((settings.pane_opacity - fraction).abs() < 1e-5);
        }
    }

    #[test]
    fn slider_spec_clamps_fractions_and_snaps_steps_cleanly() {
        let spec = SLIDER_FONT_SIZE; // 9.0..=28.0 step 0.5
        assert!((spec.fraction_for(9.0) - 0.0).abs() < 1e-5);
        assert!((spec.fraction_for(28.0) - 1.0).abs() < 1e-5);
        assert!((spec.fraction_for(2.0) - 0.0).abs() < 1e-5);
        assert!((spec.fraction_for(99.0) - 1.0).abs() < 1e-5);
        assert!((spec.fraction_for(f32::NAN) - 0.0).abs() < 1e-5);

        // Snapping to 0.5px increments and clamping out-of-range fractions
        assert!((spec.value_for_fraction(-0.5) - 9.0).abs() < 1e-5);
        assert!((spec.value_for_fraction(1.5) - 28.0).abs() < 1e-5);
        assert!((spec.value_for_fraction(f32::INFINITY) - 9.0).abs() < 1e-5);

        let mid = spec.value_for_fraction(0.5);
        assert!((mid - 18.5).abs() < 1e-5, "expected 18.5, got {mid}");

        // Idle timeout snaps to 500ms increments
        let idle = SLIDER_IDLE_TIMEOUT_MS.value_for_fraction(0.07);
        assert_eq!(idle % 500.0, 0.0);
        assert!((500.0..=15_000.0).contains(&idle));

        // Degenerate zero-span range never produces NaN
        let degenerate = SliderSpec::new(10.0, 10.0, 1.0);
        assert_eq!(degenerate.fraction_for(10.0), 0.0);
        assert_eq!(degenerate.value_for_fraction(0.5), 10.0);
    }

    #[test]
    fn row_level_search_filters_precisely_without_dumping_unrelated_rows() {
        let cursor_rows = matching_setting_rows("cursor");
        assert_eq!(
            cursor_rows,
            vec![SettingRowId::CursorShape, SettingRowId::CursorBlink]
        );

        let opacity_rows = matching_setting_rows("opacity");
        assert_eq!(
            opacity_rows,
            vec![
                SettingRowId::WindowOpacity,
                SettingRowId::PaneOpacity,
                SettingRowId::UnfocusedPaneOpacity
            ]
        );

        let scroll_rows = matching_setting_rows("scroll");
        assert_eq!(
            scroll_rows,
            vec![
                SettingRowId::SmoothScrolling,
                SettingRowId::ElasticOverscroll,
                SettingRowId::ScrollbarVisibility,
                SettingRowId::ScrollbackLines,
                SettingRowId::ScrollMultiplier,
                SettingRowId::ScrollToBottomOnInput
            ]
        );

        let font_rows = matching_setting_rows("font");
        assert!(font_rows.contains(&SettingRowId::FontFamily));
        assert!(font_rows.contains(&SettingRowId::FontSize));
        assert!(font_rows.contains(&SettingRowId::LineHeight));
        assert!(!font_rows.contains(&SettingRowId::CursorShape));

        assert!(matching_setting_rows("zzzz-nonexistent-token").is_empty());
        assert!(matching_setting_rows("   ").is_empty());

        let padding_rows = matching_setting_rows("padding");
        assert!(padding_rows.contains(&SettingRowId::PanePadding));
        assert!(padding_rows.contains(&SettingRowId::PanePaddingY));
        assert!(matching_setting_rows("horizontal").contains(&SettingRowId::PanePadding));
        assert!(!matching_setting_rows("horizontal").contains(&SettingRowId::PanePaddingY));
        assert!(matching_setting_rows("vertical").contains(&SettingRowId::PanePaddingY));
        assert!(!matching_setting_rows("vertical").contains(&SettingRowId::PanePadding));
        assert_eq!(matching_setting_rows("margin"), vec![SettingRowId::PaneMargin]);
        assert!(matching_setting_rows("outer").contains(&SettingRowId::PaneMargin));
        assert!(matching_setting_rows("inner").contains(&SettingRowId::PanePadding));
        assert!(matching_setting_rows("inner").contains(&SettingRowId::PanePaddingY));
        assert!(matching_setting_rows("gutter").contains(&SettingRowId::PaneMargin));
    }

    #[test]
    fn mcp_skills_themes_and_shortcuts_search_filtering_works() {
        let servers = vec![
            McpServerEntry {
                name: "github".to_string(),
                source: ".mcp.json".to_string(),
                scope: ConfigScope::Project,
                transport: McpTransport::Stdio {
                    command: "npx".to_string(),
                    args: vec!["@modelcontextprotocol/server-github".to_string()],
                },
                enabled: true,
            },
            McpServerEntry {
                name: "linear".to_string(),
                source: "~/.claude.json".to_string(),
                scope: ConfigScope::User,
                transport: McpTransport::Http {
                    url: "https://mcp.linear.app/sse".to_string(),
                },
                enabled: true,
            },
        ];
        assert_eq!(matching_mcp_servers(&servers, "mcp").len(), 2);
        assert_eq!(matching_mcp_servers(&servers, "linear").len(), 1);
        assert_eq!(matching_mcp_servers(&servers, "http").len(), 1);
        assert!(matching_mcp_servers(&servers, "postgres").is_empty());

        let skills = vec![
            SkillEntry {
                name: "pstack-review".to_string(),
                description: "Review pull requests and diff hunks".to_string(),
                scope: ConfigScope::Project,
                source_dir: ".agents/skills".to_string(),
                path: PathBuf::from("/repo/.agents/skills/pstack-review/SKILL.md"),
                body_preview: String::new(),
            },
            SkillEntry {
                name: "ego-browser".to_string(),
                description: "Automate Chromium browser checks".to_string(),
                scope: ConfigScope::User,
                source_dir: "~/.agents/skills".to_string(),
                path: PathBuf::from("/Users/test/.agents/skills/ego-browser/SKILL.md"),
                body_preview: String::new(),
            },
        ];
        assert_eq!(matching_skills(&skills, "skill").len(), 2);
        assert_eq!(matching_skills(&skills, "chromium").len(), 1);
        assert_eq!(matching_skills(&skills, "pstack").len(), 1);

        assert_eq!(matching_theme_packs("dracula").len(), 1);
        assert_eq!(matching_theme_packs("ansi").len(), BUILTIN_THEMES.len());
        assert!(!matching_shortcuts("⌘,").is_empty());
        assert!(!matching_shortcuts("split").is_empty());
    }

    #[test]
    fn keyboard_navigation_handles_cmd_digits_and_wrapping_arrows() {
        assert_eq!(
            category_for_key_event("1", true, false, false, false, SettingsCategory::Keyboard, false),
            Some(SettingsCategory::General)
        );
        assert_eq!(
            category_for_key_event("2", true, false, false, false, SettingsCategory::General, false),
            Some(SettingsCategory::Agents)
        );
        assert_eq!(
            category_for_key_event("3", true, false, false, false, SettingsCategory::General, false),
            Some(SettingsCategory::Appearance)
        );
        assert_eq!(
            category_for_key_event("7", true, false, false, false, SettingsCategory::Appearance, false),
            Some(SettingsCategory::Keyboard)
        );
        assert_eq!(
            category_for_key_event("9", true, false, false, false, SettingsCategory::Appearance, false),
            Some(SettingsCategory::Sessions)
        );
        assert_eq!(
            category_for_key_event("0", true, false, false, false, SettingsCategory::Appearance, false),
            None
        );
        assert_eq!(
            category_for_key_event("up", false, false, false, false, SettingsCategory::General, true),
            Some(SettingsCategory::Diagnostics)
        );
        assert_eq!(
            category_for_key_event("down", false, false, false, false, SettingsCategory::Agents, true),
            Some(SettingsCategory::Appearance)
        );
        assert_eq!(
            category_for_key_event("down", false, false, false, false, SettingsCategory::FilesAndEditor, true),
            Some(SettingsCategory::Terminal)
        );
        assert_eq!(
            category_for_key_event("down", false, false, false, false, SettingsCategory::Diagnostics, true),
            Some(SettingsCategory::General)
        );
        // Arrows ignored when text field active or search active
        assert_eq!(
            category_for_key_event("down", false, false, false, false, SettingsCategory::Appearance, false),
            None
        );
    }

    #[test]
    fn agent_runtime_and_display_search_covers_pi_omp_acp_fold_and_thinking() {
        let pi_rows = matching_setting_rows("pi");
        assert!(pi_rows.contains(&SettingRowId::AgentDefaultBackend));
        assert!(pi_rows.contains(&SettingRowId::AgentCustomPiBinary));
        assert!(pi_rows.contains(&SettingRowId::PiSyncJson));
        assert!(matching_setting_rows("bundled").contains(&SettingRowId::EmuBundledExtensions));
        assert!(matching_setting_rows("extensions").contains(&SettingRowId::EmuBundledExtensions));
        assert!(matching_setting_rows("workflows").contains(&SettingRowId::EmuBundledExtensions));
        assert!(matching_setting_rows("sync").contains(&SettingRowId::PiSyncJson));

        let omp_rows = matching_setting_rows("omp");
        assert!(omp_rows.contains(&SettingRowId::AgentDefaultBackend));
        assert!(omp_rows.contains(&SettingRowId::AgentProtocolMode));
        assert!(omp_rows.contains(&SettingRowId::AgentCustomOmpBinary));
        assert!(omp_rows.contains(&SettingRowId::PiSyncJson));
        assert!(matching_setting_rows("config.yml").contains(&SettingRowId::PiSyncJson));

        let acp_rows = matching_setting_rows("acp");
        assert!(acp_rows.contains(&SettingRowId::AgentProtocolMode));
        assert!(acp_rows.contains(&SettingRowId::AgentAutoFoldTools));

        let fold_rows = matching_setting_rows("fold");
        assert_eq!(
            fold_rows,
            vec![
                SettingRowId::AgentAutoFoldTools,
                SettingRowId::FoldOutputLongerThan
            ]
        );

        let thinking_rows = matching_setting_rows("thinking");
        assert!(thinking_rows.contains(&SettingRowId::AgentThinkingVisibility));
        assert!(matching_setting_rows("hide tool activity")
            .contains(&SettingRowId::AgentSurface(AgentSurfaceRowId::ToolDisplay)));
        assert!(matching_setting_rows("tight layout").contains(&SettingRowId::AgentCompactTranscript));

        assert_eq!(format_with_commas(16_384), "16,384");
        assert_eq!(format_with_commas(20_000), "20,000");
        assert_eq!(format_with_commas(500), "500");

        let diff_rows = matching_setting_rows("diff");
        assert!(diff_rows.contains(&SettingRowId::AgentInlineToolDiffs));
        assert!(diff_rows.contains(&SettingRowId::DiffRail));

        let plan_rows = matching_setting_rows("plan");
        assert!(plan_rows.contains(&SettingRowId::AgentPermissionMode));
        assert!(plan_rows.contains(&SettingRowId::AgentShowPlanWidget));

        let emu_rows = matching_setting_rows("emu");
        assert!(emu_rows.contains(&SettingRowId::AgentDefaultBackend));
        assert!(emu_rows.contains(&SettingRowId::EmuBundledExtensions));

        let bypass_rows = matching_setting_rows("bypass");
        assert_eq!(bypass_rows, vec![SettingRowId::AgentPermissionMode]);

        let cost_rows = matching_setting_rows("cost");
        assert_eq!(cost_rows, vec![SettingRowId::AgentShowTokenCost]);

        let discovered = vec![
            DiscoveredAgentConfig {
                label: "OMP Global Config".to_string(),
                path: PathBuf::from("/Users/test/.omp/agent/config.yml"),
                kind: AgentConfigKind::OmpConfig,
                scope: AgentConfigScope::Global,
                exists: true,
                summary: "model: claude-sonnet-4-6".to_string(),
            },
            DiscoveredAgentConfig {
                label: "CLAUDE.md".to_string(),
                path: PathBuf::from("/work/repo/CLAUDE.md"),
                kind: AgentConfigKind::Instructions,
                scope: AgentConfigScope::Project,
                exists: true,
                summary: "Project Instructions (42 lines)".to_string(),
            },
        ];
        assert_eq!(matching_agent_configs(&discovered, "omp").len(), 1);
        assert_eq!(matching_agent_configs(&discovered, "claude.md").len(), 1);
        assert_eq!(matching_agent_configs(&discovered, "project").len(), 1);
    }

    #[test]
    fn resolves_mcp_config_paths_for_project_and_home_sources() {
        let project = Path::new("/work/term-emu");
        let home = Path::new("/Users/tester");

        assert_eq!(
            resolve_mcp_source_path(".mcp.json", Some(project), Some(home)),
            Some(PathBuf::from("/work/term-emu/.mcp.json"))
        );
        assert_eq!(
            resolve_mcp_source_path("~/.claude.json", Some(project), Some(home)),
            Some(PathBuf::from("/Users/tester/.claude.json"))
        );
        assert_eq!(
            resolve_mcp_source_path("/etc/mcp.json", Some(project), Some(home)),
            Some(PathBuf::from("/etc/mcp.json"))
        );
        assert_eq!(resolve_mcp_source_path("  ", Some(project), Some(home)), None);
    }

    #[test]
    fn formats_mcp_and_skills_diagnostics_cleanly() {
        let servers = vec![McpServerEntry {
            name: "github".to_string(),
            source: ".mcp.json".to_string(),
            scope: ConfigScope::Project,
            transport: McpTransport::Stdio {
                command: "npx".to_string(),
                args: vec!["server-github".to_string()],
            },
            enabled: true,
        }];
        let skills = vec![SkillEntry {
            name: "review".to_string(),
            description: "Code review".to_string(),
            scope: ConfigScope::User,
            source_dir: "~/.agents/skills".to_string(),
            path: PathBuf::from("/Users/test/.agents/skills/review/SKILL.md"),
            body_preview: String::new(),
        }];
        let summary = format_mcp_skills_diagnostics(&servers, &skills);
        assert!(summary.contains("1 MCP server(s), 1 skill(s)"));
        assert!(summary.contains("[MCP Project] github (enabled)"));
        assert!(summary.contains("[Skill User] review"));
    }

    #[test]
    fn terminal_scrolling_programs_and_prompt_search_entries_resolve() {
        assert!(matching_setting_rows("smooth").contains(&SettingRowId::SmoothScrolling));
        assert!(matching_setting_rows("elastic").contains(&SettingRowId::ElasticOverscroll));
        assert!(matching_setting_rows("scrollbar").contains(&SettingRowId::ScrollbarVisibility));
        assert!(matching_setting_rows("three finger").contains(&SettingRowId::ThreeFingerSwipes));
        assert!(
            matching_setting_rows("native program")
                .contains(&SettingRowId::NativeProgramSurfaces)
        );
        assert!(
            matching_setting_rows("command output").contains(&SettingRowId::NativeCommandOutput)
        );
        assert!(
            matching_setting_rows("fold output").contains(&SettingRowId::FoldOutputLongerThan)
        );
        assert!(matching_setting_rows("completion").contains(&SettingRowId::NativeCompletion));
        assert!(
            matching_setting_rows("composer editing")
                .contains(&SettingRowId::NativeComposerEditing)
        );
        assert!(
            matching_setting_rows("ide command composer")
                .contains(&SettingRowId::TerminalIdeComposer)
        );
        assert!(matching_setting_rows("chrome contrast").contains(&SettingRowId::ChromeContrast));
        assert!(matching_setting_rows("autocorrect").contains(&SettingRowId::AutocorrectInChat));

        let prompt_rows = matching_setting_rows("prompt");
        assert!(prompt_rows.contains(&SettingRowId::NativePrompt));
        assert!(prompt_rows.contains(&SettingRowId::PromptPreset));
        assert!(prompt_rows.contains(&SettingRowId::PromptCustomGlyph));
        assert!(prompt_rows.contains(&SettingRowId::PromptColors));
        assert!(prompt_rows.contains(&SettingRowId::PromptFill));
        assert!(prompt_rows.contains(&SettingRowId::PromptShape));
        assert!(prompt_rows.contains(&SettingRowId::PromptFrame));
        assert!(prompt_rows.contains(&SettingRowId::PromptSeparators));
        assert!(prompt_rows.contains(&SettingRowId::PromptGitStyle));
        assert!(prompt_rows.contains(&SettingRowId::PromptDirectoryStyle));
        assert!(prompt_rows.contains(&SettingRowId::PromptIcons));
        assert!(prompt_rows.contains(&SettingRowId::PromptClockStyle));
        assert!(prompt_rows.contains(&SettingRowId::PromptBlankLine));
        assert!(prompt_rows.contains(&SettingRowId::PromptSegments));
    }

    #[test]
    fn tool_rows_are_discoverable_by_behavior() {
        let mut entries = SettingsCategory::sidebar_entries();
        assert!(entries.any(|entry| matches!(entry, SettingsSidebarEntry::Heading("App"))));
        let mut sys_entries = SettingsCategory::sidebar_entries();
        assert!(sys_entries.any(|entry| matches!(entry, SettingsSidebarEntry::Heading("System"))));
        for (query, row, category) in [
            ("show hidden files", SettingRowId::FilesHidden, SettingsCategory::FilesAndEditor),
            ("diff rail", SettingRowId::DiffRail, SettingsCategory::Git),
            ("collapse untracked files", SettingRowId::CollapseUntracked, SettingsCategory::Git),
            ("ask before multiline paste", SettingRowId::ConfirmPaste, SettingsCategory::Terminal),
            ("brightness", SettingRowId::ColorBrightness, SettingsCategory::Appearance),
            ("liquid glass", SettingRowId::WindowMaterial, SettingsCategory::Appearance),
            ("tab size", SettingRowId::EditorTabSize, SettingsCategory::FilesAndEditor),
        ] {
            assert_eq!(row_category(row), category);
            assert!(matching_setting_rows(query).contains(&row));
        }
    }

    #[test]
    fn sidebar_lists_every_top_level_category_once_without_emu_group() {
        assert!(!SettingsCategory::sidebar_entries().any(|e| matches!(e, SettingsSidebarEntry::Heading("Emu"))));
        let grouped: Vec<_> = SettingsCategory::sidebar_categories().collect();
        for category in SettingsCategory::SHORTCUT_CATEGORIES.iter().copied() {
            assert_eq!(grouped.iter().filter(|&&c| c == category).count(), 1, "{category:?}");
        }
        assert_eq!(grouped.iter().filter(|&&c| c == SettingsCategory::Diagnostics).count(), 1);
    }

    #[test]
    fn tern_stepper_helpers_clamp_and_step_cleanly() {
        assert_eq!(step_scroll_speed_percent(100, 10), 110);
        assert_eq!(step_scroll_speed_percent(100, -10), 90);
        assert_eq!(step_scroll_speed_percent(25, -10), 25);
        assert_eq!(step_scroll_speed_percent(300, 10), 300);

        assert_eq!(step_scrollback_lines(10_000, true), 15_000);
        assert_eq!(step_scrollback_lines(10_000, false), 5_000);
        assert_eq!(step_scrollback_lines(500, false), 500);
        assert_eq!(step_scrollback_lines(500_000, true), 500_000);

        assert_eq!(step_fold_output_lines(0, true), 200);
        assert_eq!(step_fold_output_lines(200, false), 0);
        assert_eq!(step_fold_output_lines(0, false), 0);
        assert_eq!(format_fold_output_lines(0), "Never");
        assert_eq!(format_fold_output_lines(100_000), "100,000 lines");

        assert_eq!(step_f32_clamped(12.0, 2.0, 0.0, 36.0), 14.0);
        assert_eq!(step_f32_clamped(0.0, -2.0, 0.0, 36.0), 0.0);
    }
}
