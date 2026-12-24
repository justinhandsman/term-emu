use crate::agent::{AgentBackend, AgentEffort, AgentMode};
use crate::agent_surface::AgentSurfaceConfig;
use crate::pi_runtime::PiSettings;
use crate::workspace::WorkspaceModel;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const SESSION_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_SEMANTIC_ESCAPE_CHARS: &str = ",│`|:\"' ()[]{}<>\t";
pub const DEFAULT_APP_ZOOM: f32 = 1.0;
pub const MIN_APP_ZOOM: f32 = 0.70;
pub const MAX_APP_ZOOM: f32 = 1.75;
pub const APP_ZOOM_STEP: f32 = 0.10;
pub const DEFAULT_CHROME_CONTRAST: f32 = 1.0;
pub const MIN_CHROME_CONTRAST: f32 = 0.7;
pub const MAX_CHROME_CONTRAST: f32 = 1.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailItemGroup {
    PrimaryViews,
    WorkspaceApps,
    Inspectors,
}

impl RailItemGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::PrimaryViews => "Primary View",
            Self::WorkspaceApps => "App",
            Self::Inspectors => "Inspector",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailItemSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub group: RailItemGroup,
    pub default_visible: bool,
}

const GIT_RAIL_ITEM_ID: &str = "builtin.scm";
const LEGACY_GIT_RAIL_ITEM_IDS: [&str; 3] = ["scm", "worktrees", "diff"];

pub const RAIL_ITEM_SPECS: &[RailItemSpec] = &[
    // Primary Views
    RailItemSpec {
        id: "inbox",
        label: "Inbox",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "notes",
        label: "Notes",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "automations",
        label: "Automations",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "kanban",
        label: "Kanban",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "design",
        label: "Design Studio",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "whiteboard",
        label: "Whiteboard",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "api-client",
        label: "API Client",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    RailItemSpec {
        id: "db-client",
        label: "DB Client",
        group: RailItemGroup::PrimaryViews,
        default_visible: true,
    },
    // Workspace Apps (hidden in rail by default for Pure Destination Rail; toggleable in Settings)
    RailItemSpec {
        id: "agent",
        label: "Coding Agent",
        group: RailItemGroup::WorkspaceApps,
        default_visible: false,
    },
    RailItemSpec {
        id: "browser",
        label: "Browser",
        group: RailItemGroup::WorkspaceApps,
        default_visible: false,
    },
    RailItemSpec {
        id: "editor",
        label: "Code Editor",
        group: RailItemGroup::WorkspaceApps,
        default_visible: false,
    },
    // Inspectors (hidden in rail by default since they also live in the Titlebar)
    RailItemSpec {
        id: "files",
        label: "Files",
        group: RailItemGroup::Inspectors,
        default_visible: false,
    },
    RailItemSpec {
        id: GIT_RAIL_ITEM_ID,
        label: "Git",
        group: RailItemGroup::Inspectors,
        default_visible: false,
    },
    RailItemSpec {
        id: "search",
        label: "Search",
        group: RailItemGroup::Inspectors,
        default_visible: false,
    },
];

pub fn default_hidden_rail_items() -> Vec<String> {
    RAIL_ITEM_SPECS
        .iter()
        .filter(|spec| !spec.default_visible)
        .map(|spec| spec.id.to_string())
        .collect()
}

fn deserialize_hidden_rail_items<'de, D>(
    deserializer: D,
) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut hidden_items = Vec::<String>::deserialize(deserializer)?;
    // Keep Git pinned if any of its old entries was pinned. The new ID keeps
    // that migration unambiguous even when both Worktrees and Diff were visible.
    let all_legacy_git_items_hidden = LEGACY_GIT_RAIL_ITEM_IDS
        .iter()
        .all(|legacy| hidden_items.iter().any(|id| id.trim() == *legacy));
    hidden_items.retain(|id| !LEGACY_GIT_RAIL_ITEM_IDS.contains(&id.trim()));
    if all_legacy_git_items_hidden && !hidden_items.iter().any(|id| id.trim() == GIT_RAIL_ITEM_ID) {
        hidden_items.push(GIT_RAIL_ITEM_ID.to_string());
    }
    Ok(hidden_items)
}

fn default_pane_padding_y() -> f32 {
    12.0
}

fn default_pane_margin() -> f32 {
    8.0
}

fn default_app_zoom() -> f32 {
    DEFAULT_APP_ZOOM
}

fn default_chrome_contrast() -> f32 {
    DEFAULT_CHROME_CONTRAST
}

fn default_true() -> bool {
    true
}

fn default_scroll_speed_percent() -> u16 {
    100
}

fn default_fold_output_lines() -> usize {
    100_000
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContrastLevel {
    #[default]
    Standard,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BellBehavior {
    #[default]
    BadgeOnly,
    VisualFlash,
    AudibleAndBadge,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseOnExit {
    #[default]
    KeepOpen,
    CloseIfClean,
    AlwaysClose,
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Always => "Always",
            Self::Never => "Never",
        }
    }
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::P10kConfig => "Your p10k config",
            Self::Tern => "Tern",
            Self::Lean => "Lean",
            Self::Classic => "Classic",
            Self::Rainbow => "Rainbow",
            Self::Pure => "Pure",
            Self::Starship => "Starship",
            Self::Spaceship => "Spaceship",
            Self::RobbyRussell => "Robby Russell",
            Self::Agnoster => "Agnoster",
            Self::CatppuccinPowerline => "Catppuccin Powerline",
            Self::GruvboxRainbow => "Gruvbox Rainbow",
            Self::PastelPowerline => "Pastel Powerline",
            Self::TokyoNight => "Tokyo Night",
        }
    }

    pub fn subtitle(&self) -> Option<&'static str> {
        match self {
            Self::P10kConfig => Some("as your ~/.p10k.zsh draws it"),
            _ => None,
        }
    }

    pub fn defaults(&self) -> PromptStyleSpec {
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

    pub fn label(&self) -> &'static str {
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
            Self::Monochrome => "Monochrome",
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

    pub fn label(&self) -> &'static str {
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

    pub fn label(&self) -> &'static str {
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

    pub fn label(&self) -> &'static str {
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

    pub fn label(&self) -> &'static str {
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Counts => "Counts",
            Self::Symbols => "Symbols",
            Self::Compact => "Compact",
            Self::BranchOnly => "Branch only",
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::FullPath => "Full path",
            Self::FromRepo => "From the repository",
            Self::LastThree => "Last three",
            Self::LastOnly => "Last only",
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Hour24 => "24-hour",
            Self::Hour24WithSeconds => "24-hour with seconds",
            Self::Hour12 => "12-hour",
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::OsIcon => "OS icon",
            Self::Directory => "Directory",
            Self::Git => "Git",
            Self::CommandDuration => "Command duration",
            Self::NodeVersion => "Node version",
            Self::RustVersion => "Rust version",
            Self::PythonVenv => "Python venv",
            Self::Context => "Context",
            Self::ExitStatus => "Exit status",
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
    pub fn style_spec(&self) -> PromptStyleSpec {
        PromptStyleSpec {
            colors: self.colors,
            fill: self.fill,
            shape: self.shape,
            frame: self.frame,
            separators: self.separators,
            git_style: self.git_style,
            directory_style: self.directory_style,
            icons: self.icons,
            clock_style: self.clock_style,
        }
    }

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

    pub fn is_customized(&self) -> bool {
        self.style_spec() != self.preset.defaults()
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

    pub fn move_segment_side(&mut self, segment: PromptSegment) {
        if let Some(pos) = self.left_segments.iter().position(|&s| s == segment) {
            self.left_segments.remove(pos);
            if !self.right_segments.contains(&segment) {
                self.right_segments.push(segment);
            }
        } else if let Some(pos) = self.right_segments.iter().position(|&s| s == segment) {
            self.right_segments.remove(pos);
            if !self.left_segments.contains(&segment) {
                self.left_segments.push(segment);
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentProtocolMode {
    #[default]
    Auto,
    Acp,
    JsonStream,
}

impl AgentProtocolMode {
    pub const ALL: &[Self] = &[Self::Auto, Self::Acp, Self::JsonStream];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Acp => "ACP (JSON-RPC)",
            Self::JsonStream => "JSON Stream",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingVisibility {
    #[default]
    Collapsed,
    Expanded,
    Hidden,
}

impl ThinkingVisibility {
    pub const ALL: &[Self] = &[Self::Collapsed, Self::Expanded, Self::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Self::Collapsed => "Collapsed",
            Self::Expanded => "Expanded",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentHarnessSettings {
    pub default_backend: AgentBackend,
    pub default_mode: AgentMode,
    pub default_effort: AgentEffort,
    pub default_model: String,
    pub protocol_mode: AgentProtocolMode,
    pub auto_fold_tools: bool,
    pub inline_tool_diffs: bool,
    pub thinking_visibility: ThinkingVisibility,
    pub show_plan_widget: bool,
    pub show_context_hud: bool,
    pub show_token_cost: bool,
    pub show_avatars_and_orb: bool,
    pub compact_transcript: bool,
    #[serde(default)]
    pub custom_pi_binary: Option<String>,
    pub custom_omp_binary: Option<String>,
    pub extra_cli_flags: String,
    /// Bundled Emu extension ids (e.g. `emu-memory`) the user turned off.
    #[serde(default)]
    pub emu_extensions_disabled: Vec<String>,
    #[serde(default)]
    pub pi: PiSettings,
}

impl Default for AgentHarnessSettings {
    fn default() -> Self {
        Self {
            default_backend: AgentBackend::Emu,
            default_mode: AgentMode::default(),
            default_effort: AgentEffort::default(),
            default_model: String::new(),
            protocol_mode: AgentProtocolMode::Auto,
            auto_fold_tools: true,
            inline_tool_diffs: true,
            thinking_visibility: ThinkingVisibility::Collapsed,
            show_plan_widget: true,
            show_context_hud: true,
            show_token_cost: true,
            show_avatars_and_orb: true,
            compact_transcript: false,
            custom_pi_binary: None,
            custom_omp_binary: None,
            extra_cli_flags: String::new(),
            emu_extensions_disabled: Vec::new(),
            pi: PiSettings::default(),
        }
    }
}

impl AgentHarnessSettings {
    pub fn sanitize(&mut self) {
        self.default_model = self.default_model.trim().to_string();
        self.extra_cli_flags = self.extra_cli_flags.trim().to_string();
        if let Some(bin) = &self.custom_pi_binary {
            let trimmed = bin.trim();
            if trimmed.is_empty() {
                self.custom_pi_binary = None;
            } else if trimmed.len() != bin.len() {
                self.custom_pi_binary = Some(trimmed.to_string());
            }
        }
        if let Some(bin) = &self.custom_omp_binary {
            let trimmed = bin.trim();
            if trimmed.is_empty() {
                self.custom_omp_binary = None;
            } else if trimmed.len() != bin.len() {
                self.custom_omp_binary = Some(trimmed.to_string());
            }
        }
        for id in &mut self.emu_extensions_disabled {
            *id = id.trim().to_string();
        }
        self.emu_extensions_disabled.retain(|id| !id.is_empty());
        self.emu_extensions_disabled.sort();
        self.emu_extensions_disabled.dedup();
        self.pi.sanitize();
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    // Material 3 Expressive & Cydonia Appearance
    pub m3_theme: String,
    #[serde(default)]
    pub m3_seed_hex: Option<String>,
    pub appearance_mode: AppearanceMode,
    pub m3_contrast: ContrastLevel,
    pub floating_cards: bool,

    // Terminal ANSI Theme, Accent & Frosted Glass
    pub theme_id: String,
    pub accent_preset: AccentPreset,
    pub window_opacity: f32,
    pub pane_opacity: f32,
    pub unfocused_pane_opacity: f32,
    pub pane_radius: f32,
    pub pane_padding: f32,
    #[serde(default = "default_pane_padding_y")]
    pub pane_padding_y: f32,
    #[serde(default = "default_pane_margin")]
    pub pane_margin: f32,
    pub ui_density: UiDensity,
    /// Full application UI & terminal zoom factor (`0.70` = 70% .. `1.75` = 175%, default `1.0`).
    #[serde(default = "default_app_zoom")]
    pub app_zoom: f32,
    /// Chrome contrast multiplier (`0.7` .. `1.4`, default `1.0`).
    #[serde(default = "default_chrome_contrast")]
    pub chrome_contrast: f32,

    // Typography & Cursor
    pub font_family: String,
    pub font_size: f32,
    pub line_height_multiplier: f32,
    pub bold_is_bright: bool,
    pub cursor_shape: CursorStyleSetting,
    pub cursor_blink: bool,

    // Terminal, Selection & Ergonomics
    pub scrollback_lines: usize,
    pub scroll_multiplier: f32,
    #[serde(default = "default_true")]
    pub smooth_scrolling: bool,
    #[serde(default = "default_true")]
    pub elastic_overscroll: bool,
    #[serde(default)]
    pub scrollbar_visibility: ScrollbarVisibility,
    #[serde(default = "default_true")]
    pub three_finger_swipes: bool,
    #[serde(default = "default_scroll_speed_percent")]
    pub scroll_speed_percent: u16,
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    pub trim_trailing_whitespace: bool,
    pub scroll_to_bottom_on_input: bool,
    pub semantic_escape_chars: String,

    // Programs & Native Command Surfaces
    #[serde(default = "default_true")]
    pub native_program_surfaces: bool,
    #[serde(default = "default_true")]
    pub native_command_output: bool,
    #[serde(default = "default_fold_output_lines")]
    pub fold_output_longer_than: usize,
    #[serde(default = "default_true")]
    pub native_completion: bool,
    #[serde(default = "default_true")]
    pub native_composer_editing: bool,
    #[serde(default = "default_true")]
    pub terminal_ide_composer_enabled: bool,
    #[serde(default = "default_true")]
    pub autocorrect_in_chat: bool,

    // Native Prompt Studio
    #[serde(default)]
    pub prompt: TerminalPromptSettings,

    // Behavior, Notifications & Shell
    #[serde(default = "default_true")]
    pub automation_notify_on_launch: bool,
    #[serde(default)]
    pub inbox_start_unread: bool,
    pub kanban_views: HashMap<crate::SpaceId, crate::kanban::KanbanViewDefaults>,
    pub notes_wide: bool,
    pub whiteboard_tool_lock: bool,
    pub design_manual_preview: bool,
    pub scm_collapse_untracked: bool,
    pub confirm_multiline_paste: bool,
    /// None follows pinned bookmarks; an explicit choice survives reloads.
    pub browser_bookmarks_bar: Option<bool>,
    pub scm_untracked_by_root: HashMap<PathBuf, bool>,
    pub whiteboard_lock_by_path: HashMap<PathBuf, bool>,
    pub diff_file_rail: Option<bool>,
    pub search_exclusions: HashMap<PathBuf, String>,
    pub show_hidden_roots: HashSet<PathBuf>,
    pub bell_behavior: BellBehavior,
    pub close_on_exit: CloseOnExit,
    pub inherit_cwd: bool,
    pub idle_timeout_ms: u64,
    pub default_shell: Option<String>,

    // Enabled/disabled pane extensions (empty = all enabled)
    pub disabled_extensions: Vec<String>,

    // Hidden items in the Slack-style vertical icon rail (by stable RailItemSpec::id)
    #[serde(
        default = "default_hidden_rail_items",
        deserialize_with = "deserialize_hidden_rail_items"
    )]
    pub hidden_rail_items: Vec<String>,

    // Coding Agent Harness (OMP & Claude ACP)
    #[serde(default)]
    pub agent_config: AgentHarnessSettings,

    // Unified Coding Agent Surface Customization (applies across all agent backends)
    #[serde(default)]
    pub agent_surface: AgentSurfaceConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            m3_theme: "baseline".to_string(),
            m3_seed_hex: None,
            appearance_mode: AppearanceMode::Dark,
            m3_contrast: ContrastLevel::Standard,
            floating_cards: true,
            theme_id: "tokyo-night-glass".to_string(),
            accent_preset: AccentPreset::ThemeDefault,
            window_opacity: 0.78,
            pane_opacity: 0.92,
            unfocused_pane_opacity: 0.88,
            pane_radius: 12.0,
            pane_padding: 12.0,
            pane_padding_y: default_pane_padding_y(),
            pane_margin: default_pane_margin(),
            ui_density: UiDensity::Comfortable,
            app_zoom: DEFAULT_APP_ZOOM,
            chrome_contrast: DEFAULT_CHROME_CONTRAST,
            font_family: "Menlo".to_string(),
            font_size: 13.5,
            line_height_multiplier: 1.28,
            bold_is_bright: true,
            cursor_shape: CursorStyleSetting::Block,
            cursor_blink: false,
            scrollback_lines: 10_000,
            scroll_multiplier: 1.0,
            smooth_scrolling: true,
            elastic_overscroll: true,
            scrollbar_visibility: ScrollbarVisibility::Automatic,
            three_finger_swipes: true,
            scroll_speed_percent: default_scroll_speed_percent(),
            option_as_meta: true,
            copy_on_select: false,
            trim_trailing_whitespace: true,
            scroll_to_bottom_on_input: true,
            semantic_escape_chars: DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string(),
            native_program_surfaces: true,
            native_command_output: true,
            fold_output_longer_than: default_fold_output_lines(),
            native_completion: true,
            native_composer_editing: true,
            terminal_ide_composer_enabled: true,
            autocorrect_in_chat: true,
            prompt: TerminalPromptSettings::default(),
            automation_notify_on_launch: true,
            inbox_start_unread: false,
            kanban_views: HashMap::new(),
            notes_wide: false,
            whiteboard_tool_lock: false,
            design_manual_preview: false,
            scm_collapse_untracked: false,
            confirm_multiline_paste: true,
            browser_bookmarks_bar: None,
            scm_untracked_by_root: HashMap::new(),
            whiteboard_lock_by_path: HashMap::new(),
            diff_file_rail: None,
            search_exclusions: HashMap::new(),
            show_hidden_roots: HashSet::new(),
            bell_behavior: BellBehavior::BadgeOnly,
            close_on_exit: CloseOnExit::KeepOpen,
            inherit_cwd: true,
            idle_timeout_ms: 1500,
            default_shell: None,
            disabled_extensions: Vec::new(),
            hidden_rail_items: default_hidden_rail_items(),
            agent_config: AgentHarnessSettings::default(),
            agent_surface: AgentSurfaceConfig::default(),
        }
    }
}

impl AppSettings {
    pub fn is_extension_enabled(&self, id: &str) -> bool {
        !self.disabled_extensions.iter().any(|d| d == id)
    }

    pub fn toggle_extension(&mut self, id: &str) {
        if let Some(pos) = self.disabled_extensions.iter().position(|d| d == id) {
            self.disabled_extensions.remove(pos);
        } else {
            self.disabled_extensions.push(id.to_string());
        }
    }

    pub fn is_rail_item_visible(&self, id: &str) -> bool {
        !self.hidden_rail_items.iter().any(|hidden| hidden == id)
    }

    pub fn set_rail_item_visible(&mut self, id: &str, visible: bool) {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return;
        }
        if visible {
            self.hidden_rail_items.retain(|hidden| hidden != trimmed);
        } else if !self
            .hidden_rail_items
            .iter()
            .any(|hidden| hidden == trimmed)
        {
            self.hidden_rail_items.push(trimmed.to_string());
        }
    }

    pub fn reset_rail_items(&mut self) {
        self.hidden_rail_items = default_hidden_rail_items();
    }

    pub fn app_zoom_percent(&self) -> u16 {
        let zoom = if self.app_zoom.is_finite() {
            self.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM)
        } else {
            DEFAULT_APP_ZOOM
        };
        (zoom * 100.0).round() as u16
    }

    pub fn step_app_zoom(&mut self, delta: f32) {
        let base = if self.app_zoom.is_finite() {
            self.app_zoom
        } else {
            DEFAULT_APP_ZOOM
        };
        let next = ((base + delta) * 100.0).round() / 100.0;
        self.app_zoom = next.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM);
    }

    pub fn reset_app_zoom(&mut self) {
        self.app_zoom = DEFAULT_APP_ZOOM;
    }

    pub fn set_chrome_contrast(&mut self, value: f32) {
        let finite = if value.is_finite() {
            value
        } else {
            DEFAULT_CHROME_CONTRAST
        };
        self.chrome_contrast =
            (finite.clamp(MIN_CHROME_CONTRAST, MAX_CHROME_CONTRAST) * 100.0).round() / 100.0;
    }

    pub fn clamp(&mut self) {
        if self.m3_theme.trim().is_empty() {
            self.m3_theme = "baseline".to_string();
        }
        if let Some(seed) = &self.m3_seed_hex {
            let trimmed = seed.trim();
            if trimmed.is_empty() {
                self.m3_seed_hex = None;
            } else if trimmed.len() != seed.len() {
                self.m3_seed_hex = Some(trimmed.to_string());
            }
        }
        if self.theme_id.trim().is_empty() {
            self.theme_id = "tokyo-night-glass".to_string();
        }
        self.font_size = self.font_size.clamp(9.0, 28.0);
        if !self.app_zoom.is_finite() {
            self.app_zoom = DEFAULT_APP_ZOOM;
        }
        self.app_zoom = (self.app_zoom.clamp(MIN_APP_ZOOM, MAX_APP_ZOOM) * 100.0).round() / 100.0;
        self.set_chrome_contrast(self.chrome_contrast);
        self.line_height_multiplier = self.line_height_multiplier.clamp(1.0, 1.8);
        self.window_opacity = self.window_opacity.clamp(0.12, 1.0);
        self.pane_opacity = self.pane_opacity.clamp(0.0, 1.0);
        self.unfocused_pane_opacity = self.unfocused_pane_opacity.clamp(0.45, 1.0);
        self.pane_radius = self.pane_radius.clamp(0.0, 24.0);
        self.pane_padding = self.pane_padding.clamp(0.0, 36.0);
        self.pane_padding_y = self.pane_padding_y.clamp(0.0, 36.0);
        self.pane_margin = self.pane_margin.clamp(0.0, 28.0);
        self.scrollback_lines = self.scrollback_lines.clamp(500, 500_000);
        self.scroll_multiplier = self.scroll_multiplier.clamp(0.25, 4.0);
        self.scroll_speed_percent = self.scroll_speed_percent.clamp(25, 300);
        self.fold_output_longer_than = self.fold_output_longer_than.min(500_000);
        self.idle_timeout_ms = self.idle_timeout_ms.clamp(500, 15_000);
        if self.semantic_escape_chars.is_empty() {
            self.semantic_escape_chars = DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string();
        }
        if let Some(shell) = &self.default_shell {
            let trimmed = shell.trim();
            if trimmed.is_empty() {
                self.default_shell = None;
            } else if trimmed.len() != shell.len() {
                self.default_shell = Some(trimmed.to_string());
            }
        }
        let mut seen_rail = HashSet::new();
        self.hidden_rail_items = self
            .hidden_rail_items
            .iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty() && seen_rail.insert(id.clone()))
            .collect();
        self.agent_config.sanitize();
        self.agent_surface.sanitize();
        self.prompt.sanitize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSession {
    pub version: u32,
    pub workspace: WorkspaceModel,
    pub settings: AppSettings,
}

impl PersistedSession {
    pub fn new(workspace: WorkspaceModel, settings: AppSettings) -> Self {
        Self {
            version: SESSION_SCHEMA_VERSION,
            workspace,
            settings,
        }
    }
}

pub fn default_session_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("session.json"))
}

/// Atomically persists the workspace & settings to `path` via temp file + rename.
pub fn save_session(path: &Path, session: &PersistedSession) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create config dir {}", parent.display()))?;
    }

    let tmp_path = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(session).context("failed to serialize session")?;
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write temp session {}", tmp_path.display()))?;
    fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to rename session into {}", path.display()))?;
    Ok(())
}

/// Loads a persisted session if the file exists, sanitizing invariants.
pub fn load_session(path: &Path) -> Result<Option<PersistedSession>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read session {}", path.display()))?;
    let mut session: PersistedSession = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse session {}", path.display()))?;
    session.workspace.sanitize();
    session.settings.clamp();
    Ok(Some(session))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_defaults_preserve_legacy_behavior_and_isolate_projects() {
        let mut settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.confirm_multiline_paste);
        assert_eq!(settings.browser_bookmarks_bar, None);
        assert!(!settings.notes_wide && !settings.design_manual_preview);
        let id = crate::SpaceId(uuid::Uuid::new_v4());
        settings.kanban_views.insert(id, crate::kanban::KanbanViewDefaults {
            compact: true,
            ..Default::default()
        });
        settings.browser_bookmarks_bar = Some(false);
        settings.scm_untracked_by_root.insert(PathBuf::from("/one"), true);
        settings.whiteboard_lock_by_path.insert(PathBuf::from("/one/board"), false);
        settings.diff_file_rail = Some(false);
        settings.show_hidden_roots.insert(PathBuf::from("/one"));
        let saved = serde_json::to_string(&settings).unwrap();
        let restored: AppSettings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.diff_file_rail, Some(false));
        assert_eq!(restored.scm_untracked_by_root, settings.scm_untracked_by_root);
        assert_eq!(restored.whiteboard_lock_by_path, settings.whiteboard_lock_by_path);
        assert_eq!(restored.browser_bookmarks_bar, Some(false));
        assert!(restored.kanban_views[&id].compact);
        assert!(restored.show_hidden_roots.contains(Path::new("/one")));
        assert!(!restored.show_hidden_roots.contains(Path::new("/two")));
    }

    #[test]
    fn inbox_start_unread_defaults_off_and_preserves_opt_in() {
        assert!(!AppSettings::default().inbox_start_unread);
        let mut legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!legacy.inbox_start_unread);
        legacy.inbox_start_unread = true;
        let saved = serde_json::to_value(legacy).unwrap();
        let restored: AppSettings = serde_json::from_value(saved).unwrap();
        assert!(restored.inbox_start_unread);
    }

    #[test]
    fn automation_launch_notifications_default_on_and_preserve_opt_out() {
        assert!(AppSettings::default().automation_notify_on_launch);
        let mut legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.automation_notify_on_launch);
        legacy.automation_notify_on_launch = false;
        let saved = serde_json::to_value(legacy).unwrap();
        let restored: AppSettings = serde_json::from_value(saved).unwrap();
        assert!(!restored.automation_notify_on_launch);
    }

    #[test]
    fn app_settings_backwards_compatible_with_missing_agent_config() {
        let legacy_json = r#"{"m3_theme":"baseline","theme_id":"tokyo-night-glass","font_size":14.0}"#;
        let parsed: AppSettings = serde_json::from_str(legacy_json).expect("legacy app settings");
        assert_eq!(parsed.agent_config, AgentHarnessSettings::default());
        assert!(parsed.agent_config.auto_fold_tools);
        assert!(parsed.agent_config.inline_tool_diffs);
        assert_eq!(
            parsed.agent_config.thinking_visibility,
            ThinkingVisibility::Collapsed
        );
        assert_eq!(parsed.agent_config.protocol_mode, AgentProtocolMode::Auto);
        assert!(parsed.agent_config.show_plan_widget);
        assert!(parsed.agent_config.show_context_hud);
        assert!(parsed.agent_config.show_token_cost);
        assert!(parsed.agent_config.show_avatars_and_orb);
        assert!(!parsed.agent_config.compact_transcript);
    }

    #[test]
    fn app_settings_agent_config_roundtrip_and_sanitize() {
        let mut settings = AppSettings {
            agent_config: AgentHarnessSettings {
                default_backend: AgentBackend::Emu,
                default_mode: AgentMode::Bypass,
                default_effort: AgentEffort::XHigh,
                default_model: "  claude-opus-4-6  ".to_string(),
                protocol_mode: AgentProtocolMode::Acp,
                auto_fold_tools: false,
                inline_tool_diffs: true,
                thinking_visibility: ThinkingVisibility::Expanded,
                show_plan_widget: true,
                show_context_hud: false,
                show_token_cost: true,
                show_avatars_and_orb: false,
                compact_transcript: true,
                custom_pi_binary: Some("  /opt/homebrew/bin/pi  ".to_string()),
                custom_omp_binary: Some("   ".to_string()),
                extra_cli_flags: "  --verbose  ".to_string(),
                pi: PiSettings::default(),
                emu_extensions_disabled: vec![
                    "  emu-memory  ".to_string(),
                    "   ".to_string(),
                    "emu-memory".to_string(),
                ],
            },
            ..AppSettings::default()
        };
        settings.clamp();
        assert_eq!(
            settings.agent_config.emu_extensions_disabled,
            vec!["emu-memory".to_string()]
        );
        assert_eq!(settings.agent_config.default_model, "claude-opus-4-6");
        assert_eq!(
            settings.agent_config.custom_pi_binary.as_deref(),
            Some("/opt/homebrew/bin/pi")
        );
        assert_eq!(settings.agent_config.custom_omp_binary, None);
        assert_eq!(settings.agent_config.extra_cli_flags, "--verbose");

        let json = serde_json::to_string(&settings).expect("serialize");
        let roundtrip: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip.agent_config, settings.agent_config);

        // Legacy persisted settings with old backend names and `custom_claude_binary` still load cleanly.
        let legacy_json = r#"{
            "default_backend": "claude_code",
            "default_mode": "auto",
            "default_effort": "medium",
            "default_model": "",
            "protocol_mode": "auto",
            "auto_fold_tools": true,
            "inline_tool_diffs": true,
            "thinking_visibility": "collapsed",
            "show_plan_widget": true,
            "show_context_hud": true,
            "show_token_cost": true,
            "show_avatars_and_orb": true,
            "compact_transcript": false,
            "custom_omp_binary": null,
            "custom_claude_binary": "/opt/homebrew/bin/claude",
            "extra_cli_flags": ""
        }"#;
        let legacy: AgentHarnessSettings =
            serde_json::from_str(legacy_json).expect("legacy agent_config deserializes");
        assert_eq!(legacy.default_backend, AgentBackend::Emu);
    }

    #[test]
    fn rail_item_defaults_toggle_dedup_and_reset() {
        let mut settings = AppSettings::default();
        // Pure Destination Rail: no "terminal" spec; only Primary Views are visible by default.
        assert!(!RAIL_ITEM_SPECS.iter().any(|spec| spec.id == "terminal"));
        assert!(settings.is_rail_item_visible("inbox"));
        assert!(settings.is_rail_item_visible("notes"));
        assert!(settings.is_rail_item_visible("automations"));
        assert!(settings.is_rail_item_visible("kanban"));
        assert!(settings.is_rail_item_visible("design"));
        assert!(settings.is_rail_item_visible("whiteboard"));
        assert!(settings.is_rail_item_visible("api-client"));
        assert!(settings.is_rail_item_visible("db-client"));
        assert!(!settings.is_rail_item_visible("agent"));
        assert!(!settings.is_rail_item_visible("browser"));
        assert!(!settings.is_rail_item_visible("editor"));
        assert!(!settings.is_rail_item_visible("files"));
        assert!(!settings.is_rail_item_visible(GIT_RAIL_ITEM_ID));
        assert!(!settings.is_rail_item_visible("search"));

        // Toggle show on an inspector and hide on a primary view (idempotent / no duplicates)
        settings.set_rail_item_visible("files", true);
        assert!(settings.is_rail_item_visible("files"));
        settings.set_rail_item_visible("inbox", false);
        settings.set_rail_item_visible("inbox", false);
        assert!(!settings.is_rail_item_visible("inbox"));
        assert_eq!(
            settings
                .hidden_rail_items
                .iter()
                .filter(|id| id.as_str() == "inbox")
                .count(),
            1
        );

        // Clamp sanitizes whitespace, empties, and duplicate entries
        settings.hidden_rail_items.push(format!("  {GIT_RAIL_ITEM_ID}  "));
        settings.hidden_rail_items.push("   ".to_string());
        settings.hidden_rail_items.push("inbox".to_string());
        settings.clamp();
        assert_eq!(
            settings
                .hidden_rail_items
                .iter()
                .filter(|id| id.as_str() == GIT_RAIL_ITEM_ID)
                .count(),
            1
        );
        assert_eq!(
            settings
                .hidden_rail_items
                .iter()
                .filter(|id| id.as_str() == "inbox")
                .count(),
            1
        );
        assert!(!settings.hidden_rail_items.iter().any(|id| id.is_empty()));

        // Reset restores defaults
        settings.reset_rail_items();
        assert_eq!(settings.hidden_rail_items, default_hidden_rail_items());
        assert!(settings.is_rail_item_visible("inbox"));
        assert!(!settings.is_rail_item_visible("agent"));
        assert!(!settings.is_rail_item_visible("files"));
    }

    #[test]
    fn app_settings_backwards_compatible_with_missing_hidden_rail_items() {
        let legacy_json =
            r#"{"m3_theme":"baseline","theme_id":"tokyo-night-glass","font_size":13.5}"#;
        let mut parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("legacy app settings");
        parsed.clamp();
        assert_eq!(parsed.hidden_rail_items, default_hidden_rail_items());
        assert!(parsed.is_rail_item_visible("inbox"));
        assert!(!parsed.is_rail_item_visible("agent"));
        assert!(!parsed.is_rail_item_visible("files"));
        assert!(!parsed.is_rail_item_visible(GIT_RAIL_ITEM_ID));
    }

    #[test]
    fn git_rail_visibility_preserves_legacy_pins_across_saves() {
        for (legacy_hidden, git_visible) in [
            (&["scm", "worktrees", "diff"][..], false),
            (&["worktrees", "diff"][..], true),
            (&["scm", "diff"][..], true),
            (&["scm", "worktrees"][..], true),
            (&["scm"][..], true),
        ] {
            let hidden: Vec<_> = legacy_hidden.iter().copied().chain(["example.pane"]).collect();
            let old_settings = serde_json::json!({ "hidden_rail_items": hidden });
            let mut settings: AppSettings =
                serde_json::from_value(old_settings).expect("legacy rail visibility");
            assert_eq!(settings.is_rail_item_visible(GIT_RAIL_ITEM_ID), git_visible);
            assert!(!settings.is_rail_item_visible("example.pane"));

            settings.set_rail_item_visible(GIT_RAIL_ITEM_ID, !git_visible);
            let saved = serde_json::to_value(&settings).expect("serialize rail visibility");
            let restored: AppSettings = serde_json::from_value(saved).expect("restore settings");
            assert_eq!(restored.is_rail_item_visible(GIT_RAIL_ITEM_ID), !git_visible);
            assert!(!restored.is_rail_item_visible("example.pane"));
        }
    }

    #[test]
    fn pane_padding_and_margin_defaults_clamping_and_backwards_compat() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.pane_padding, 12.0);
        assert_eq!(defaults.pane_padding_y, 12.0);
        assert_eq!(defaults.pane_margin, 8.0);

        // Lower-bound clamping allows exact 0.0 and rejects negatives
        let mut low = AppSettings {
            pane_padding: -5.0,
            pane_padding_y: -1.0,
            pane_margin: -4.0,
            ..AppSettings::default()
        };
        low.clamp();
        assert_eq!(low.pane_padding, 0.0);
        assert_eq!(low.pane_padding_y, 0.0);
        assert_eq!(low.pane_margin, 0.0);

        // Upper-bound clamping enforces 36.0 for inner padding X/Y and 28.0 for outer margin
        let mut high = AppSettings {
            pane_padding: 48.0,
            pane_padding_y: 99.0,
            pane_margin: 40.0,
            ..AppSettings::default()
        };
        high.clamp();
        assert_eq!(high.pane_padding, 36.0);
        assert_eq!(high.pane_padding_y, 36.0);
        assert_eq!(high.pane_margin, 28.0);

        // Older session.json without pane_padding_y / pane_margin deserializes cleanly with defaults
        let legacy_json = r#"{"pane_padding":0.0,"theme_id":"tokyo-night-glass"}"#;
        let mut parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("legacy pane padding json");
        parsed.clamp();
        assert_eq!(parsed.pane_padding, 0.0);
        assert_eq!(parsed.pane_padding_y, 12.0);
        assert_eq!(parsed.pane_margin, 8.0);
    }

    #[test]
    fn terminal_scrolling_and_programs_defaults_clamping_and_backwards_compat() {
        let defaults = AppSettings::default();
        assert!(defaults.smooth_scrolling);
        assert!(defaults.elastic_overscroll);
        assert_eq!(defaults.scrollbar_visibility, ScrollbarVisibility::Automatic);
        assert!(defaults.three_finger_swipes);
        assert_eq!(defaults.scroll_speed_percent, 100);
        assert_eq!(defaults.scrollback_lines, 10_000);
        assert!(defaults.native_program_surfaces);
        assert!(defaults.native_command_output);
        assert_eq!(defaults.fold_output_longer_than, 100_000);
        assert!(defaults.native_completion);
        assert!(defaults.native_composer_editing);
        assert!(defaults.autocorrect_in_chat);

        // ScrollbarVisibility ALL and labels
        assert_eq!(ScrollbarVisibility::ALL.len(), 3);
        assert_eq!(ScrollbarVisibility::Automatic.label(), "Automatic");
        assert_eq!(ScrollbarVisibility::Always.label(), "Always");
        assert_eq!(ScrollbarVisibility::Never.label(), "Never");

        // Clamping: lower and upper bounds
        let mut low = AppSettings {
            scrollback_lines: 100,
            scroll_speed_percent: 5,
            fold_output_longer_than: 0,
            ..AppSettings::default()
        };
        low.clamp();
        assert_eq!(low.scrollback_lines, 500);
        assert_eq!(low.scroll_speed_percent, 25);
        assert_eq!(low.fold_output_longer_than, 0);

        let mut high = AppSettings {
            scrollback_lines: 900_000,
            scroll_speed_percent: 900,
            fold_output_longer_than: 999_999,
            ..AppSettings::default()
        };
        high.clamp();
        assert_eq!(high.scrollback_lines, 500_000);
        assert_eq!(high.scroll_speed_percent, 300);
        assert_eq!(high.fold_output_longer_than, 500_000);

        // Extended scrollback upper range accepts 200_000 without clamping down to 100_000
        let mut mid = AppSettings {
            scrollback_lines: 200_000,
            ..AppSettings::default()
        };
        mid.clamp();
        assert_eq!(mid.scrollback_lines, 200_000);

        // Backwards compatibility with legacy JSON lacking all new keys
        let legacy_json = r#"{"theme_id":"tokyo-night-glass","font_size":14.0}"#;
        let mut parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("legacy json without scrolling/programs");
        parsed.clamp();
        assert!(parsed.smooth_scrolling);
        assert!(parsed.elastic_overscroll);
        assert_eq!(parsed.scrollbar_visibility, ScrollbarVisibility::Automatic);
        assert!(parsed.three_finger_swipes);
        assert_eq!(parsed.scroll_speed_percent, 100);
        assert!(parsed.native_program_surfaces);
        assert!(parsed.native_command_output);
        assert_eq!(parsed.fold_output_longer_than, 100_000);
        assert!(parsed.native_completion);
        assert!(parsed.native_composer_editing);
        assert!(parsed.autocorrect_in_chat);
        assert_eq!(parsed.prompt, TerminalPromptSettings::default());

        // Round-trip non-default values
        let custom = AppSettings {
            smooth_scrolling: false,
            elastic_overscroll: false,
            scrollbar_visibility: ScrollbarVisibility::Always,
            three_finger_swipes: false,
            scroll_speed_percent: 175,
            scrollback_lines: 250_000,
            native_program_surfaces: false,
            native_command_output: false,
            fold_output_longer_than: 0,
            native_completion: false,
            native_composer_editing: false,
            autocorrect_in_chat: false,
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&custom).expect("serialize custom settings");
        let roundtrip: AppSettings =
            serde_json::from_str(&json).expect("deserialize custom settings");
        assert_eq!(roundtrip, custom);
    }

    #[test]
    fn prompt_settings_presets_customization_segments_and_roundtrip() {
        let mut prompt = TerminalPromptSettings::default();
        assert!(prompt.enabled);
        assert_eq!(prompt.preset, PromptPreset::Classic);
        assert_eq!(prompt.colors, PromptColorScheme::Classic);
        assert_eq!(prompt.fill, PromptFill::Text);
        assert_eq!(prompt.shape, PromptShape::Arrow);
        assert_eq!(prompt.frame, PromptFrame::None);
        assert_eq!(prompt.separators, PromptSeparator::Dot);
        assert_eq!(prompt.git_style, PromptGitStyle::Counts);
        assert_eq!(prompt.directory_style, PromptDirectoryStyle::FullPath);
        assert!(prompt.icons);
        assert_eq!(prompt.clock_style, PromptClockStyle::Hour24WithSeconds);
        assert!(prompt.blank_line);
        assert!(prompt.custom_prompt_glyph.is_empty());
        assert_eq!(
            prompt.left_segments,
            vec![
                PromptSegment::OsIcon,
                PromptSegment::Directory,
                PromptSegment::Git,
                PromptSegment::CommandDuration,
            ]
        );
        assert_eq!(
            prompt.right_segments,
            vec![
                PromptSegment::ExitStatus,
                PromptSegment::NodeVersion,
                PromptSegment::Context,
                PromptSegment::Clock,
            ]
        );
        assert!(!prompt.is_customized());

        // Preset metadata & subtitles
        assert_eq!(PromptPreset::ALL.len(), 14);
        assert_eq!(PromptPreset::P10kConfig.label(), "Your p10k config");
        assert_eq!(
            PromptPreset::P10kConfig.subtitle(),
            Some("as your ~/.p10k.zsh draws it")
        );
        for preset in PromptPreset::ALL {
            assert!(!preset.label().is_empty());
            if *preset != PromptPreset::P10kConfig {
                assert_eq!(preset.subtitle(), None);
            }
            prompt.apply_preset(*preset);
            assert_eq!(prompt.preset, *preset);
            assert!(!prompt.is_customized());
        }

        // Exact enum labels for key options
        assert_eq!(PromptGitStyle::BranchOnly.label(), "Branch only");
        assert_eq!(PromptGitStyle::GitParen.label(), "git:(main)");
        assert_eq!(PromptDirectoryStyle::FromRepo.label(), "From the repository");
        assert_eq!(
            PromptClockStyle::Hour24WithSeconds.label(),
            "24-hour with seconds"
        );
        assert_eq!(PromptSegment::ALL.len(), 12);
        assert_eq!(PromptColorScheme::ALL.len(), 14);
        assert_eq!(PromptFill::ALL.len(), 2);
        assert_eq!(PromptShape::ALL.len(), 7);
        assert_eq!(PromptFrame::ALL.len(), 3);
        assert_eq!(PromptSeparator::ALL.len(), 4);
        assert_eq!(PromptGitStyle::ALL.len(), 5);
        assert_eq!(PromptDirectoryStyle::ALL.len(), 4);
        assert_eq!(PromptClockStyle::ALL.len(), 3);

        // Customization detection
        prompt.apply_preset(PromptPreset::Tern);
        assert!(!prompt.is_customized());
        prompt.shape = PromptShape::Fade;
        assert!(prompt.is_customized());
        prompt.apply_preset(PromptPreset::Tern);
        assert!(!prompt.is_customized());
        prompt.icons = false;
        assert!(prompt.is_customized());

        // Segment toggling and side moving
        let mut seg_prompt = TerminalPromptSettings::default();
        // Toggle off existing left segment
        seg_prompt.toggle_segment(PromptSegment::Git, false);
        assert!(!seg_prompt.left_segments.contains(&PromptSegment::Git));
        assert!(!seg_prompt.right_segments.contains(&PromptSegment::Git));
        // Toggle on inactive segment onto right side
        seg_prompt.toggle_segment(PromptSegment::RustVersion, true);
        assert!(seg_prompt.right_segments.contains(&PromptSegment::RustVersion));
        assert!(!seg_prompt.left_segments.contains(&PromptSegment::RustVersion));
        // Move segment from right to left
        seg_prompt.move_segment_side(PromptSegment::RustVersion);
        assert!(seg_prompt.left_segments.contains(&PromptSegment::RustVersion));
        assert!(!seg_prompt.right_segments.contains(&PromptSegment::RustVersion));
        // Move segment from left back to right
        seg_prompt.move_segment_side(PromptSegment::RustVersion);
        assert!(!seg_prompt.left_segments.contains(&PromptSegment::RustVersion));
        assert!(seg_prompt.right_segments.contains(&PromptSegment::RustVersion));
        // Moving an inactive segment is a no-op
        seg_prompt.move_segment_side(PromptSegment::Host);
        assert!(!seg_prompt.left_segments.contains(&PromptSegment::Host));
        assert!(!seg_prompt.right_segments.contains(&PromptSegment::Host));

        // Sanitize bounds custom_prompt_glyph to 8 chars and deduplicates segments
        seg_prompt.custom_prompt_glyph = "  ❯➜★◆●■▲▼◆extra  ".to_string();
        seg_prompt.left_segments = vec![
            PromptSegment::Directory,
            PromptSegment::Directory,
            PromptSegment::OsIcon,
        ];
        seg_prompt.right_segments = vec![
            PromptSegment::Clock,
            PromptSegment::Directory, // duplicates left_segments
            PromptSegment::Clock,
        ];
        seg_prompt.sanitize();
        assert_eq!(seg_prompt.custom_prompt_glyph.chars().count(), 8);
        assert_eq!(seg_prompt.custom_prompt_glyph, "❯➜★◆●■▲▼");
        assert_eq!(
            seg_prompt.left_segments,
            vec![PromptSegment::Directory, PromptSegment::OsIcon]
        );
        assert_eq!(seg_prompt.right_segments, vec![PromptSegment::Clock]);

        // Round-trip serialization
        let json = serde_json::to_string(&seg_prompt).expect("serialize prompt");
        let roundtrip: TerminalPromptSettings =
            serde_json::from_str(&json).expect("deserialize prompt");
        assert_eq!(roundtrip, seg_prompt);

        // Partial prompt JSON deserializes missing fields to defaults
        let partial_json = r#"{"enabled":false,"preset":"tokyo_night"}"#;
        let partial: TerminalPromptSettings =
            serde_json::from_str(partial_json).expect("deserialize partial prompt");
        assert!(!partial.enabled);
        assert_eq!(partial.preset, PromptPreset::TokyoNight);
        assert!(partial.icons);
        assert!(partial.blank_line);
        assert_eq!(partial.left_segments, default_prompt_left_segments());
        assert_eq!(partial.right_segments, default_prompt_right_segments());
    }

    #[test]
    fn app_zoom_defaults_clamps_steps_and_deserializes_legacy_json() {
        let mut settings = AppSettings::default();
        assert_eq!(settings.app_zoom, DEFAULT_APP_ZOOM);
        assert_eq!(settings.app_zoom_percent(), 100);

        settings.step_app_zoom(APP_ZOOM_STEP);
        assert_eq!(settings.app_zoom_percent(), 110);
        settings.step_app_zoom(APP_ZOOM_STEP);
        assert_eq!(settings.app_zoom_percent(), 120);
        settings.step_app_zoom(-APP_ZOOM_STEP);
        assert_eq!(settings.app_zoom_percent(), 110);

        // Step far past upper and lower limits
        for _ in 0..20 {
            settings.step_app_zoom(APP_ZOOM_STEP);
        }
        assert_eq!(settings.app_zoom, MAX_APP_ZOOM);
        assert_eq!(settings.app_zoom_percent(), 175);

        for _ in 0..25 {
            settings.step_app_zoom(-APP_ZOOM_STEP);
        }
        assert_eq!(settings.app_zoom, MIN_APP_ZOOM);
        assert_eq!(settings.app_zoom_percent(), 70);

        settings.reset_app_zoom();
        assert_eq!(settings.app_zoom, DEFAULT_APP_ZOOM);
        assert_eq!(settings.app_zoom_percent(), 100);

        // Clamp non-finite and out-of-range values
        settings.app_zoom = f32::NAN;
        settings.clamp();
        assert_eq!(settings.app_zoom, DEFAULT_APP_ZOOM);

        settings.app_zoom = 9.0;
        settings.clamp();
        assert_eq!(settings.app_zoom, MAX_APP_ZOOM);

        settings.app_zoom = -2.0;
        settings.clamp();
        assert_eq!(settings.app_zoom, MIN_APP_ZOOM);

        // Legacy JSON missing app_zoom deserializes cleanly to 1.0
        let legacy_json =
            r#"{"m3_theme":"baseline","theme_id":"tokyo-night-glass","font_size":14.0}"#;
        let parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("deserialize legacy settings without zoom");
        assert_eq!(parsed.app_zoom, DEFAULT_APP_ZOOM);
        assert_eq!(parsed.app_zoom_percent(), 100);
    }

    #[test]
    fn terminal_ide_composer_and_chrome_contrast_defaults_clamping_and_legacy_compat() {
        let mut defaults = AppSettings::default();
        assert!(defaults.terminal_ide_composer_enabled);
        assert_eq!(defaults.chrome_contrast, DEFAULT_CHROME_CONTRAST);

        defaults.set_chrome_contrast(0.2);
        assert_eq!(defaults.chrome_contrast, MIN_CHROME_CONTRAST);

        defaults.set_chrome_contrast(2.5);
        assert_eq!(defaults.chrome_contrast, MAX_CHROME_CONTRAST);

        defaults.set_chrome_contrast(f32::NAN);
        assert_eq!(defaults.chrome_contrast, DEFAULT_CHROME_CONTRAST);

        defaults.set_chrome_contrast(1.25);
        assert_eq!(defaults.chrome_contrast, 1.25);

        defaults.chrome_contrast = 5.0;
        defaults.clamp();
        assert_eq!(defaults.chrome_contrast, MAX_CHROME_CONTRAST);

        // Legacy JSON missing terminal_ide_composer_enabled and chrome_contrast
        let legacy_json =
            r#"{"m3_theme":"baseline","theme_id":"tokyo-night-glass","font_size":14.0}"#;
        let mut parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("deserialize legacy settings");
        parsed.clamp();
        assert!(parsed.terminal_ide_composer_enabled);
        assert_eq!(parsed.chrome_contrast, 1.0);

        // Round-trip non-default values
        parsed.terminal_ide_composer_enabled = false;
        parsed.set_chrome_contrast(1.3);
        let json = serde_json::to_string(&parsed).expect("serialize settings");
        let roundtrip: AppSettings = serde_json::from_str(&json).expect("deserialize settings");
        assert!(!roundtrip.terminal_ide_composer_enabled);
        assert_eq!(roundtrip.chrome_contrast, 1.3);
    }
}
