use crate::pi_runtime::PiAppearanceSettings;
use serde::{Deserialize, Serialize};

pub const MIN_PROSE_FONT_SCALE: f32 = 0.85;
pub const MAX_PROSE_FONT_SCALE: f32 = 1.30;
pub const MIN_CODE_FONT_SCALE: f32 = 0.85;
pub const MAX_CODE_FONT_SCALE: f32 = 1.25;
pub const MIN_THINKING_MAX_HEIGHT_PX: u16 = 140;
pub const MAX_THINKING_MAX_HEIGHT_PX: u16 = 560;
pub const MIN_SHELL_CMD_PREVIEW_LINES: u16 = 1;
pub const MAX_SHELL_CMD_PREVIEW_LINES: u16 = 20;
pub const MIN_SHELL_OUTPUT_PREVIEW_LINES: u16 = 2;
pub const MAX_SHELL_OUTPUT_PREVIEW_LINES: u16 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentSurfacePreset {
    #[default]
    TernMinimal,
    CompactDense,
    StudioRich,
    ZenCanvas,
    CodeReview,
    ShellConsole,
    DeepDive,
    QuickChat,
    SidePanel,
    ReadingRoom,
    Presentation,
    AgentMonitor,
}

impl AgentSurfacePreset {
    pub const ALL: &'static [Self] = &[
        Self::TernMinimal,
        Self::CompactDense,
        Self::StudioRich,
        Self::ZenCanvas,
        Self::CodeReview,
        Self::ShellConsole,
        Self::DeepDive,
        Self::QuickChat,
        Self::SidePanel,
        Self::ReadingRoom,
        Self::Presentation,
        Self::AgentMonitor,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::TernMinimal => "Tern Minimal",
            Self::CompactDense => "Compact Dense",
            Self::StudioRich => "Studio Rich",
            Self::ZenCanvas => "Zen Canvas",
            Self::CodeReview => "Code Review",
            Self::ShellConsole => "Shell Console",
            Self::DeepDive => "Deep Dive",
            Self::QuickChat => "Quick Chat",
            Self::SidePanel => "Side Panel",
            Self::ReadingRoom => "Reading Room",
            Self::Presentation => "Presentation",
            Self::AgentMonitor => "Agent Monitor",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::TernMinimal => {
                "Minimal floating header, balanced 780px transcript, italic narrative thinking, grouped file pills, and frameless floating pill composer"
            }
            Self::CompactDense => {
                "High-density wide 940px canvas, compact floating pill composer, condensed tools, and quiet collapsible thinking"
            }
            Self::StudioRich => {
                "Standard studio header, wide 940px canvas, verbose tools with split diffs, detailed status line, suggestions, and live subagent previews"
            }
            Self::ZenCanvas => {
                "Hidden header, narrow reading column, comfortable spacing, minimal bar composer, minimal status line, and blank empty state"
            }
            Self::CodeReview => {
                "Full-width split diffs with line numbers, grouped reads and collapsible thinking"
            }
            Self::ShellConsole => {
                "Dense full-width commands, long output previews and a bordered composer"
            }
            Self::DeepDive => {
                "Roomy transcript with tall expanded thinking and compact tool summaries"
            }
            Self::QuickChat => {
                "Short conversational turns, starter suggestions and no thinking or tool activity"
            }
            Self::SidePanel => {
                "Compact left-aligned cards, short previews and minimal controls for narrow panes"
            }
            Self::ReadingRoom => {
                "Large prose in a quiet reading column with inline figures and reduced motion"
            }
            Self::Presentation => {
                "Wide canvas with large text, full-width prompts and no live previews"
            }
            Self::AgentMonitor => {
                "Dense activity log with live subagent previews, token usage and detailed status"
            }
        }
    }

    pub fn to_config(&self) -> AgentSurfaceConfig {
        match self {
            Self::TernMinimal => AgentSurfaceConfig {
                preset: Some(Self::TernMinimal),
                header_style: AgentHeaderStyle::Minimal,
                transcript_width: AgentTranscriptWidth::Balanced,
                density: AgentLayoutDensity::Balanced,
                empty_hero_style: AgentEmptyHeroStyle::TernBrand,
                prose_font_scale: 1.0,
                code_font_scale: 1.0,
                large_headings: true,
                colorful_markdown: true,
                render_mermaid: true,
                render_svg_figures: true,
                render_embedded_images: true,
                user_bubble_alignment: UserBubbleAlignment::RightPill,
                user_bubble_style: UserBubbleStyle::SoftFill,
                thinking_style: AgentThinkingStyle::TernNarrative,
                thinking_max_height_px: 260,
                omit_thinking_summaries: false,
                show_turn_time: true,
                show_token_usage: false,
                show_token_cost: true,
                tool_display_mode: AgentToolDisplayMode::TernInline,
                group_file_reads: true,
                shell_cmd_preview_lines: 4,
                shell_output_preview_lines: 8,
                shell_syntax_highlight: true,
                diff_style: AgentDiffStyle::InlineUnified,
                diff_line_numbers: true,
                color_blind_mode: false,
                subagent_live_preview: true,
                composer_shape: AgentComposerShape::FloatingPill,
                status_line_preset: AgentStatusLinePreset::Default,
                status_line_separator: "Dot".to_string(),
                transparent_status_line: false,
                context_reactive_line: AgentContextLineMode::MeterOnly,
                model_picker_style: AgentModelPickerStyle::AnchoredPopover,
                segments: AgentComposerSegments::default(),
                dark_surface_theme: "titanium".to_string(),
                light_surface_theme: "light".to_string(),
                backdrop_tint: 0,
                session_accent: true,
                motion: AgentMotionMode::Full,
            },
            Self::CompactDense => AgentSurfaceConfig {
                preset: Some(Self::CompactDense),
                header_style: AgentHeaderStyle::Minimal,
                transcript_width: AgentTranscriptWidth::Wide,
                density: AgentLayoutDensity::Compact,
                empty_hero_style: AgentEmptyHeroStyle::Minimal,
                prose_font_scale: 0.95,
                code_font_scale: 0.95,
                large_headings: false,
                user_bubble_alignment: UserBubbleAlignment::LeftCard,
                user_bubble_style: UserBubbleStyle::SoftFill,
                thinking_style: AgentThinkingStyle::CollapsiblePill,
                thinking_max_height_px: 180,
                show_token_usage: true,
                tool_display_mode: AgentToolDisplayMode::Compact,
                group_file_reads: true,
                shell_cmd_preview_lines: 2,
                shell_output_preview_lines: 4,
                diff_style: AgentDiffStyle::Compact,
                composer_shape: AgentComposerShape::FloatingPill,
                status_line_preset: AgentStatusLinePreset::Compact,
                status_line_separator: "Pipe".to_string(),
                context_reactive_line: AgentContextLineMode::MeterOnly,
                segments: AgentComposerSegments {
                    show_generation_rate: true,
                    show_permission_badge: true,
                    ..AgentComposerSegments::default()
                },
                ..Self::TernMinimal.to_config()
            },
            Self::StudioRich => AgentSurfaceConfig {
                preset: Some(Self::StudioRich),
                header_style: AgentHeaderStyle::Standard,
                transcript_width: AgentTranscriptWidth::Wide,
                density: AgentLayoutDensity::Balanced,
                empty_hero_style: AgentEmptyHeroStyle::Suggestions,
                user_bubble_alignment: UserBubbleAlignment::LeftCard,
                user_bubble_style: UserBubbleStyle::AccentTint,
                thinking_style: AgentThinkingStyle::Expanded,
                thinking_max_height_px: 340,
                show_turn_time: true,
                show_token_usage: true,
                show_token_cost: true,
                tool_display_mode: AgentToolDisplayMode::Verbose,
                group_file_reads: false,
                shell_cmd_preview_lines: 8,
                shell_output_preview_lines: 16,
                diff_style: AgentDiffStyle::Split,
                diff_line_numbers: true,
                subagent_live_preview: true,
                composer_shape: AgentComposerShape::StatusBand,
                status_line_preset: AgentStatusLinePreset::Detailed,
                status_line_separator: "Thin chevron".to_string(),
                context_reactive_line: AgentContextLineMode::TopBar,
                segments: AgentComposerSegments {
                    show_generation_rate: true,
                    show_permission_badge: true,
                    ..AgentComposerSegments::default()
                },
                ..Self::TernMinimal.to_config()
            },
            Self::ZenCanvas => AgentSurfaceConfig {
                preset: Some(Self::ZenCanvas),
                header_style: AgentHeaderStyle::Hidden,
                transcript_width: AgentTranscriptWidth::Narrow,
                density: AgentLayoutDensity::Comfortable,
                empty_hero_style: AgentEmptyHeroStyle::Blank,
                prose_font_scale: 1.05,
                user_bubble_alignment: UserBubbleAlignment::RightPill,
                user_bubble_style: UserBubbleStyle::Minimal,
                thinking_style: AgentThinkingStyle::Hairline,
                show_turn_time: false,
                show_token_usage: false,
                show_token_cost: false,
                tool_display_mode: AgentToolDisplayMode::TernInline,
                composer_shape: AgentComposerShape::MinimalBar,
                status_line_preset: AgentStatusLinePreset::Minimal,
                status_line_separator: "None".to_string(),
                transparent_status_line: true,
                context_reactive_line: AgentContextLineMode::Off,
                segments: AgentComposerSegments {
                    show_model_pill: true,
                    show_provider_icon: false,
                    show_thinking_badge: false,
                    show_cwd: false,
                    show_git_branch: false,
                    show_context_meter: false,
                    show_cost_pill: false,
                    show_generation_rate: false,
                    show_hook_status: false,
                    show_permission_badge: false,
                },
                ..Self::TernMinimal.to_config()
            },
            Self::CodeReview => AgentSurfaceConfig {
                preset: Some(*self),
                header_style: AgentHeaderStyle::Minimal,
                transcript_width: AgentTranscriptWidth::Full,
                thinking_style: AgentThinkingStyle::CollapsiblePill,
                group_file_reads: true,
                composer_shape: AgentComposerShape::BorderedBox,
                ..Self::StudioRich.to_config()
            },
            Self::ShellConsole => AgentSurfaceConfig {
                preset: Some(*self),
                transcript_width: AgentTranscriptWidth::Full,
                user_bubble_alignment: UserBubbleAlignment::FullBand,
                tool_display_mode: AgentToolDisplayMode::Verbose,
                shell_cmd_preview_lines: 12,
                shell_output_preview_lines: 32,
                diff_style: AgentDiffStyle::InlineUnified,
                composer_shape: AgentComposerShape::BorderedBox,
                status_line_preset: AgentStatusLinePreset::Powerline,
                ..Self::CompactDense.to_config()
            },
            Self::DeepDive => AgentSurfaceConfig {
                preset: Some(*self),
                density: AgentLayoutDensity::Comfortable,
                thinking_style: AgentThinkingStyle::Expanded,
                thinking_max_height_px: MAX_THINKING_MAX_HEIGHT_PX,
                tool_display_mode: AgentToolDisplayMode::Compact,
                composer_shape: AgentComposerShape::BorderedBox,
                ..Self::TernMinimal.to_config()
            },
            Self::QuickChat => AgentSurfaceConfig {
                preset: Some(*self),
                transcript_width: AgentTranscriptWidth::Balanced,
                density: AgentLayoutDensity::Compact,
                empty_hero_style: AgentEmptyHeroStyle::Suggestions,
                prose_font_scale: 1.0,
                user_bubble_style: UserBubbleStyle::AccentTint,
                thinking_style: AgentThinkingStyle::Hidden,
                tool_display_mode: AgentToolDisplayMode::Hidden,
                subagent_live_preview: false,
                composer_shape: AgentComposerShape::FloatingPill,
                ..Self::ZenCanvas.to_config()
            },
            Self::SidePanel => AgentSurfaceConfig {
                preset: Some(*self),
                density: AgentLayoutDensity::Compact,
                prose_font_scale: 0.95,
                code_font_scale: 0.9,
                large_headings: false,
                user_bubble_alignment: UserBubbleAlignment::LeftCard,
                user_bubble_style: UserBubbleStyle::Bordered,
                tool_display_mode: AgentToolDisplayMode::Compact,
                shell_cmd_preview_lines: 1,
                shell_output_preview_lines: 2,
                diff_style: AgentDiffStyle::Compact,
                ..Self::ZenCanvas.to_config()
            },
            Self::ReadingRoom => AgentSurfaceConfig {
                preset: Some(*self),
                prose_font_scale: 1.2,
                code_font_scale: 1.1,
                thinking_style: AgentThinkingStyle::Hidden,
                tool_display_mode: AgentToolDisplayMode::Hidden,
                subagent_live_preview: false,
                motion: AgentMotionMode::Reduced,
                ..Self::ZenCanvas.to_config()
            },
            Self::Presentation => AgentSurfaceConfig {
                preset: Some(*self),
                transcript_width: AgentTranscriptWidth::Wide,
                prose_font_scale: MAX_PROSE_FONT_SCALE,
                code_font_scale: MAX_CODE_FONT_SCALE,
                user_bubble_alignment: UserBubbleAlignment::FullBand,
                user_bubble_style: UserBubbleStyle::AccentTint,
                thinking_style: AgentThinkingStyle::Hidden,
                tool_display_mode: AgentToolDisplayMode::Compact,
                subagent_live_preview: false,
                ..Self::ZenCanvas.to_config()
            },
            Self::AgentMonitor => AgentSurfaceConfig {
                preset: Some(*self),
                transcript_width: AgentTranscriptWidth::Full,
                density: AgentLayoutDensity::Compact,
                large_headings: false,
                thinking_style: AgentThinkingStyle::Hairline,
                tool_display_mode: AgentToolDisplayMode::Compact,
                diff_style: AgentDiffStyle::Compact,
                shell_cmd_preview_lines: 2,
                shell_output_preview_lines: 4,
                ..Self::StudioRich.to_config()
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentHeaderStyle {
    #[default]
    Minimal,
    Standard,
    Hidden,
}

impl AgentHeaderStyle {
    pub const ALL: &'static [Self] = &[Self::Minimal, Self::Standard, Self::Hidden];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Minimal => "Minimal",
            Self::Standard => "Standard",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentTranscriptWidth {
    Narrow,
    #[default]
    Balanced,
    Wide,
    Full,
}

impl AgentTranscriptWidth {
    pub const ALL: &'static [Self] = &[Self::Narrow, Self::Balanced, Self::Wide, Self::Full];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Narrow => "Narrow (660px)",
            Self::Balanced => "Balanced (780px)",
            Self::Wide => "Wide (940px)",
            Self::Full => "Full",
        }
    }

    pub fn max_width_px(&self) -> Option<f32> {
        match self {
            Self::Narrow => Some(660.0),
            Self::Balanced => Some(780.0),
            Self::Wide => Some(940.0),
            Self::Full => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentLayoutDensity {
    Compact,
    #[default]
    Balanced,
    Comfortable,
}

impl AgentLayoutDensity {
    pub const ALL: &'static [Self] = &[Self::Compact, Self::Balanced, Self::Comfortable];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Balanced => "Balanced",
            Self::Comfortable => "Comfortable",
        }
    }

    pub fn inter_turn_gap_px(&self) -> f32 {
        match self {
            Self::Compact => 10.0,
            Self::Balanced => 18.0,
            Self::Comfortable => 26.0,
        }
    }

    pub fn intra_turn_gap_px(&self) -> f32 {
        match self {
            Self::Compact => 4.0,
            Self::Balanced => 8.0,
            Self::Comfortable => 12.0,
        }
    }

    pub fn message_pad_y_px(&self) -> f32 {
        match self {
            Self::Compact => 6.0,
            Self::Balanced => 10.0,
            Self::Comfortable => 14.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentEmptyHeroStyle {
    #[default]
    TernBrand,
    Minimal,
    Suggestions,
    Blank,
}

impl AgentEmptyHeroStyle {
    pub const ALL: &'static [Self] = &[
        Self::TernBrand,
        Self::Minimal,
        Self::Suggestions,
        Self::Blank,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::TernBrand => "Emu Brand",
            Self::Minimal => "Minimal",
            Self::Suggestions => "Suggestions",
            Self::Blank => "Blank",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UserBubbleAlignment {
    #[default]
    RightPill,
    LeftCard,
    FullBand,
}

impl UserBubbleAlignment {
    pub const ALL: &'static [Self] = &[Self::RightPill, Self::LeftCard, Self::FullBand];

    pub fn label(&self) -> &'static str {
        match self {
            Self::RightPill => "Right Pill",
            Self::LeftCard => "Left Card",
            Self::FullBand => "Full Band",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UserBubbleStyle {
    #[default]
    SoftFill,
    Bordered,
    AccentTint,
    Minimal,
}

impl UserBubbleStyle {
    pub const ALL: &'static [Self] = &[
        Self::SoftFill,
        Self::Bordered,
        Self::AccentTint,
        Self::Minimal,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::SoftFill => "Soft Fill",
            Self::Bordered => "Bordered",
            Self::AccentTint => "Accent Tint",
            Self::Minimal => "Minimal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentThinkingStyle {
    #[default]
    TernNarrative,
    CollapsiblePill,
    Hairline,
    Expanded,
    Hidden,
}

impl AgentThinkingStyle {
    pub const ALL: &'static [Self] = &[
        Self::TernNarrative,
        Self::CollapsiblePill,
        Self::Hairline,
        Self::Expanded,
        Self::Hidden,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::TernNarrative => "Tern Narrative",
            Self::CollapsiblePill => "Collapsible Pill",
            Self::Hairline => "Hairline",
            Self::Expanded => "Expanded",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolDisplayMode {
    #[default]
    TernInline,
    Compact,
    Verbose,
    Hidden,
}

impl AgentToolDisplayMode {
    pub const ALL: &'static [Self] = &[
        Self::TernInline,
        Self::Compact,
        Self::Verbose,
        Self::Hidden,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::TernInline => "Tern Inline",
            Self::Compact => "Compact",
            Self::Verbose => "Verbose",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentDiffStyle {
    #[default]
    InlineUnified,
    Split,
    Compact,
}

impl AgentDiffStyle {
    pub const ALL: &'static [Self] = &[Self::InlineUnified, Self::Split, Self::Compact];

    pub fn label(&self) -> &'static str {
        match self {
            Self::InlineUnified => "Inline Unified",
            Self::Split => "Split",
            Self::Compact => "Compact",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentComposerShape {
    #[default]
    FloatingPill,
    StatusBand,
    MinimalBar,
    BorderedBox,
}

impl AgentComposerShape {
    pub const ALL: &'static [Self] = &[
        Self::FloatingPill,
        Self::StatusBand,
        Self::MinimalBar,
        Self::BorderedBox,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::FloatingPill => "Floating Pill",
            Self::StatusBand => "Status Band",
            Self::MinimalBar => "Minimal Bar",
            Self::BorderedBox => "Bordered Box",
        }
    }

    pub fn to_pi_str(&self) -> &'static str {
        match self {
            Self::FloatingPill => "Floating Pill",
            Self::StatusBand => "Status Band (Default)",
            Self::MinimalBar => "Minimal Bar",
            Self::BorderedBox => "Bordered Box",
        }
    }

    pub fn from_pi_str(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.contains("floating") || lower.contains("pill") {
            Some(Self::FloatingPill)
        } else if lower.contains("status") || lower.contains("band") {
            Some(Self::StatusBand)
        } else if lower.contains("minimal") {
            Some(Self::MinimalBar)
        } else if lower.contains("bordered") || lower.contains("box") {
            Some(Self::BorderedBox)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatusLinePreset {
    #[default]
    Default,
    Compact,
    Detailed,
    Minimal,
    Powerline,
}

impl AgentStatusLinePreset {
    pub const ALL: &'static [Self] = &[
        Self::Default,
        Self::Compact,
        Self::Detailed,
        Self::Minimal,
        Self::Powerline,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Compact => "Compact",
            Self::Detailed => "Detailed",
            Self::Minimal => "Minimal",
            Self::Powerline => "Powerline",
        }
    }

    pub fn from_pi_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "compact" => Some(Self::Compact),
            "detailed" => Some(Self::Detailed),
            "minimal" => Some(Self::Minimal),
            "powerline" => Some(Self::Powerline),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentContextLineMode {
    Embedded,
    TopBar,
    #[default]
    MeterOnly,
    Off,
}

impl AgentContextLineMode {
    pub const ALL: &'static [Self] = &[Self::Embedded, Self::TopBar, Self::MeterOnly, Self::Off];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Embedded => "Embedded",
            Self::TopBar => "Top Bar",
            Self::MeterOnly => "Meter Only",
            Self::Off => "Off",
        }
    }

    pub fn from_pi_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "embedded" => Some(Self::Embedded),
            "top bar" | "top_bar" | "topbar" => Some(Self::TopBar),
            "meter only" | "meter_only" | "meteronly" => Some(Self::MeterOnly),
            "off" | "none" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentModelPickerStyle {
    #[default]
    AnchoredPopover,
    CenteredModal,
}

impl AgentModelPickerStyle {
    pub const ALL: &'static [Self] = &[Self::AnchoredPopover, Self::CenteredModal];

    pub fn label(&self) -> &'static str {
        match self {
            Self::AnchoredPopover => "Anchored Popover",
            Self::CenteredModal => "Centered Modal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMotionMode {
    #[default]
    Full,
    Reduced,
    Off,
}

impl AgentMotionMode {
    pub const ALL: &'static [Self] = &[Self::Full, Self::Reduced, Self::Off];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Reduced => "Reduced",
            Self::Off => "Off",
        }
    }

    pub fn from_pi_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "reduced" => Some(Self::Reduced),
            "off" | "none" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentComposerSegments {
    pub show_model_pill: bool,
    pub show_provider_icon: bool,
    pub show_thinking_badge: bool,
    pub show_cwd: bool,
    pub show_git_branch: bool,
    pub show_context_meter: bool,
    pub show_cost_pill: bool,
    pub show_generation_rate: bool,
    pub show_hook_status: bool,
    pub show_permission_badge: bool,
}

impl Default for AgentComposerSegments {
    fn default() -> Self {
        Self {
            show_model_pill: true,
            show_provider_icon: true,
            show_thinking_badge: true,
            show_cwd: true,
            show_git_branch: true,
            show_context_meter: true,
            show_cost_pill: true,
            show_generation_rate: false,
            show_hook_status: false,
            show_permission_badge: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSurfaceConfig {
    pub preset: Option<AgentSurfacePreset>,
    pub header_style: AgentHeaderStyle,
    pub transcript_width: AgentTranscriptWidth,
    pub density: AgentLayoutDensity,
    pub empty_hero_style: AgentEmptyHeroStyle,
    pub prose_font_scale: f32,
    pub code_font_scale: f32,
    pub large_headings: bool,
    pub colorful_markdown: bool,
    pub render_mermaid: bool,
    pub render_svg_figures: bool,
    pub render_embedded_images: bool,
    pub user_bubble_alignment: UserBubbleAlignment,
    pub user_bubble_style: UserBubbleStyle,
    pub thinking_style: AgentThinkingStyle,
    pub thinking_max_height_px: u16,
    pub omit_thinking_summaries: bool,
    pub show_turn_time: bool,
    pub show_token_usage: bool,
    pub show_token_cost: bool,
    pub tool_display_mode: AgentToolDisplayMode,
    pub group_file_reads: bool,
    pub shell_cmd_preview_lines: u16,
    pub shell_output_preview_lines: u16,
    pub shell_syntax_highlight: bool,
    pub diff_style: AgentDiffStyle,
    pub diff_line_numbers: bool,
    pub color_blind_mode: bool,
    pub subagent_live_preview: bool,
    pub composer_shape: AgentComposerShape,
    pub status_line_preset: AgentStatusLinePreset,
    pub status_line_separator: String,
    pub transparent_status_line: bool,
    pub context_reactive_line: AgentContextLineMode,
    pub model_picker_style: AgentModelPickerStyle,
    pub segments: AgentComposerSegments,
    pub dark_surface_theme: String,
    pub light_surface_theme: String,
    /// Native surface backdrop tint in percent, independent of Pi appearance and layout.
    #[serde(default)]
    pub backdrop_tint: u8,
    pub session_accent: bool,
    pub motion: AgentMotionMode,
}

impl Default for AgentSurfaceConfig {
    fn default() -> Self {
        AgentSurfacePreset::TernMinimal.to_config()
    }
}

impl AgentSurfaceConfig {
    pub fn sanitize(&mut self) {
        self.prose_font_scale = if self.prose_font_scale.is_finite() {
            self.prose_font_scale
                .clamp(MIN_PROSE_FONT_SCALE, MAX_PROSE_FONT_SCALE)
        } else {
            1.0
        };
        self.code_font_scale = if self.code_font_scale.is_finite() {
            self.code_font_scale
                .clamp(MIN_CODE_FONT_SCALE, MAX_CODE_FONT_SCALE)
        } else {
            1.0
        };
        self.thinking_max_height_px = self
            .thinking_max_height_px
            .clamp(MIN_THINKING_MAX_HEIGHT_PX, MAX_THINKING_MAX_HEIGHT_PX);
        self.shell_cmd_preview_lines = self
            .shell_cmd_preview_lines
            .clamp(MIN_SHELL_CMD_PREVIEW_LINES, MAX_SHELL_CMD_PREVIEW_LINES);
        self.shell_output_preview_lines = self.shell_output_preview_lines.clamp(
            MIN_SHELL_OUTPUT_PREVIEW_LINES,
            MAX_SHELL_OUTPUT_PREVIEW_LINES,
        );

        let sep = self.status_line_separator.trim();
        if sep.is_empty() {
            self.status_line_separator = "Dot".to_string();
        } else if sep.len() != self.status_line_separator.len() {
            self.status_line_separator = sep.to_string();
        }

        self.backdrop_tint = self.backdrop_tint.min(100);
        let dark = self.dark_surface_theme.trim();
        if dark.is_empty() {
            self.dark_surface_theme = "titanium".to_string();
        } else if dark.len() != self.dark_surface_theme.len() {
            self.dark_surface_theme = dark.to_string();
        }

        let light = self.light_surface_theme.trim();
        if light.is_empty() {
            self.light_surface_theme = "light".to_string();
        } else if light.len() != self.light_surface_theme.len() {
            self.light_surface_theme = light.to_string();
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.sanitize();
        self
    }

    pub fn apply_preset(&mut self, preset: AgentSurfacePreset) {
        *self = Self {
            dark_surface_theme: std::mem::take(&mut self.dark_surface_theme),
            light_surface_theme: std::mem::take(&mut self.light_surface_theme),
            backdrop_tint: self.backdrop_tint,
            ..preset.to_config()
        };
    }

    /// Layout identity is independent of the saved preset tag, themes and backdrop.
    pub fn matching_preset(&self) -> Option<AgentSurfacePreset> {
        let layout = |mut cfg: Self| {
            cfg.preset = None;
            cfg.dark_surface_theme.clear();
            cfg.light_surface_theme.clear();
            cfg.backdrop_tint = 0;
            cfg
        };
        let normalized = layout(self.clone());
        AgentSurfacePreset::ALL
            .iter()
            .copied()
            .find(|preset| normalized == layout(preset.to_config()))
    }

    /// Pulls shared visual settings from [`PiAppearanceSettings`] into this surface config so
    /// edits in Pi Settings -> Appearance immediately reflect across all agent surfaces.
    pub fn apply_from_pi_appearance(&mut self, pi: &PiAppearanceSettings) {
        let dark = pi.dark_theme.trim();
        if !dark.is_empty() {
            self.dark_surface_theme = dark.to_string();
        }
        let light = pi.light_theme.trim();
        if !light.is_empty() {
            self.light_surface_theme = light.to_string();
        }
        self.color_blind_mode = pi.color_blind_mode;
        if let Some(shape) = AgentComposerShape::from_pi_str(&pi.composer_shape) {
            self.composer_shape = shape;
        }
        self.segments.show_generation_rate = pi.generation_rate;
        if let Some(preset) = AgentStatusLinePreset::from_pi_str(&pi.status_line_preset) {
            self.status_line_preset = preset;
        }
        let sep = pi.status_line_separator.trim();
        if !sep.is_empty() {
            self.status_line_separator = sep.to_string();
        }
        if let Some(mode) = AgentContextLineMode::from_pi_str(&pi.context_reactive_line) {
            self.context_reactive_line = mode;
        }
        self.session_accent = pi.session_accent;
        self.transparent_status_line = pi.transparent_status_line;
        self.segments.show_hook_status = pi.show_hook_status;
        self.large_headings = pi.large_headings;
        self.colorful_markdown = pi.colorful_markdown;
        self.render_mermaid = pi.render_mermaid;
        self.render_svg_figures = pi.render_svg_figures;
        self.render_embedded_images = pi.render_embedded_images;
        if pi.tight_layout {
            self.density = AgentLayoutDensity::Compact;
        } else if self.density == AgentLayoutDensity::Compact {
            self.density = AgentLayoutDensity::Balanced;
        }
        if let Some(motion) = AgentMotionMode::from_pi_str(&pi.motion) {
            self.motion = motion;
        }
        self.subagent_live_preview = pi.subagent_live_preview;
        if pi.hide_tool_activity {
            self.tool_display_mode = AgentToolDisplayMode::Hidden;
        } else if self.tool_display_mode == AgentToolDisplayMode::Hidden {
            self.tool_display_mode = AgentToolDisplayMode::TernInline;
        }
        self.show_token_usage = pi.show_token_usage;
        self.show_turn_time = pi.show_turn_time;
        self.shell_syntax_highlight = pi.shell_visualization;
        self.sanitize();
        self.preset = self.matching_preset();
    }

    /// Pushes shared visual settings from this surface config into [`PiAppearanceSettings`] so
    /// edits in the live Customize Surface Drawer stay 100% synced with Pi Settings -> Appearance.
    pub fn sync_to_pi_appearance(&self, pi: &mut PiAppearanceSettings) {
        let clean = self.clone().sanitized();
        pi.dark_theme = clean.dark_surface_theme;
        pi.light_theme = clean.light_surface_theme;
        pi.color_blind_mode = clean.color_blind_mode;
        pi.composer_shape = clean.composer_shape.to_pi_str().to_string();
        pi.generation_rate = clean.segments.show_generation_rate;
        pi.status_line_preset = clean.status_line_preset.label().to_string();
        pi.status_line_separator = clean.status_line_separator;
        pi.context_reactive_line = clean.context_reactive_line.label().to_string();
        pi.session_accent = clean.session_accent;
        pi.transparent_status_line = clean.transparent_status_line;
        pi.show_hook_status = clean.segments.show_hook_status;
        pi.large_headings = clean.large_headings;
        pi.colorful_markdown = clean.colorful_markdown;
        pi.render_mermaid = clean.render_mermaid;
        pi.render_svg_figures = clean.render_svg_figures;
        pi.render_embedded_images = clean.render_embedded_images;
        pi.tight_layout = clean.density == AgentLayoutDensity::Compact;
        pi.motion = clean.motion.label().to_string();
        pi.subagent_live_preview = clean.subagent_live_preview;
        pi.hide_tool_activity = clean.tool_display_mode == AgentToolDisplayMode::Hidden;
        pi.show_token_usage = clean.show_token_usage;
        pi.show_turn_time = clean.show_turn_time;
        pi.shell_visualization = clean.shell_syntax_highlight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::AppSettings;

    #[test]
    fn default_config_is_tern_minimal_preset() {
        let cfg = AgentSurfaceConfig::default();
        assert_eq!(cfg.preset, Some(AgentSurfacePreset::TernMinimal));
        assert_eq!(cfg, AgentSurfacePreset::TernMinimal.to_config());
        assert_eq!(cfg.header_style, AgentHeaderStyle::Minimal);
        assert_eq!(cfg.transcript_width, AgentTranscriptWidth::Balanced);
        assert_eq!(cfg.transcript_width.max_width_px(), Some(780.0));
        assert_eq!(cfg.density, AgentLayoutDensity::Balanced);
        assert_eq!(cfg.empty_hero_style, AgentEmptyHeroStyle::TernBrand);
        assert_eq!(cfg.user_bubble_alignment, UserBubbleAlignment::RightPill);
        assert_eq!(cfg.user_bubble_style, UserBubbleStyle::SoftFill);
        assert_eq!(cfg.thinking_style, AgentThinkingStyle::TernNarrative);
        assert_eq!(cfg.tool_display_mode, AgentToolDisplayMode::TernInline);
        assert!(cfg.group_file_reads);
        assert!(cfg.shell_syntax_highlight);
        assert_eq!(cfg.composer_shape, AgentComposerShape::FloatingPill);
        assert_eq!(cfg.model_picker_style, AgentModelPickerStyle::AnchoredPopover);
        assert!(!cfg.segments.show_hook_status);
        assert!(!cfg.segments.show_permission_badge);
        assert!(!cfg.segments.show_generation_rate);
        assert!(!cfg.show_token_usage);
        assert!(cfg.show_turn_time);
        assert!(cfg.show_token_cost);
    }

    #[test]
    fn all_presets_produce_distinct_expected_profiles() {
        assert_eq!(AgentSurfacePreset::ALL.len(), 12);
        let mut labels = std::collections::HashSet::new();
        for preset in AgentSurfacePreset::ALL {
            assert!(labels.insert(preset.label()));
            assert!(!preset.label().is_empty());
            assert!(!preset.description().is_empty());
            let cfg = preset.to_config();
            assert_eq!(cfg.preset, Some(*preset));
            assert_eq!(cfg.matching_preset(), Some(*preset));
            assert_eq!(cfg.clone().sanitized(), cfg);
        }

        let compact = AgentSurfacePreset::CompactDense.to_config();
        assert_eq!(compact.density, AgentLayoutDensity::Compact);
        assert_eq!(compact.transcript_width, AgentTranscriptWidth::Wide);
        assert_eq!(compact.transcript_width.max_width_px(), Some(940.0));
        assert_eq!(compact.user_bubble_style, UserBubbleStyle::SoftFill);
        assert_eq!(compact.composer_shape, AgentComposerShape::FloatingPill);
        assert_eq!(compact.status_line_preset, AgentStatusLinePreset::Compact);
        assert_eq!(compact.tool_display_mode, AgentToolDisplayMode::Compact);
        assert_eq!(compact.thinking_style, AgentThinkingStyle::CollapsiblePill);

        let studio = AgentSurfacePreset::StudioRich.to_config();
        assert_eq!(studio.header_style, AgentHeaderStyle::Standard);
        assert_eq!(studio.transcript_width, AgentTranscriptWidth::Wide);
        assert_eq!(studio.tool_display_mode, AgentToolDisplayMode::Verbose);
        assert_eq!(studio.diff_style, AgentDiffStyle::Split);
        assert_eq!(studio.status_line_preset, AgentStatusLinePreset::Detailed);
        assert_eq!(studio.empty_hero_style, AgentEmptyHeroStyle::Suggestions);
        assert!(studio.subagent_live_preview);

        let zen = AgentSurfacePreset::ZenCanvas.to_config();
        assert_eq!(zen.header_style, AgentHeaderStyle::Hidden);
        assert_eq!(zen.transcript_width, AgentTranscriptWidth::Narrow);
        assert_eq!(zen.transcript_width.max_width_px(), Some(660.0));
        assert_eq!(zen.density, AgentLayoutDensity::Comfortable);
        assert_eq!(zen.composer_shape, AgentComposerShape::MinimalBar);
        assert_eq!(zen.status_line_preset, AgentStatusLinePreset::Minimal);
        assert_eq!(zen.empty_hero_style, AgentEmptyHeroStyle::Blank);
    }

    #[test]
    fn width_and_density_metrics_are_monotonic() {
        assert_eq!(AgentTranscriptWidth::Narrow.max_width_px(), Some(660.0));
        assert_eq!(AgentTranscriptWidth::Balanced.max_width_px(), Some(780.0));
        assert_eq!(AgentTranscriptWidth::Wide.max_width_px(), Some(940.0));
        assert_eq!(AgentTranscriptWidth::Full.max_width_px(), None);

        assert!(
            AgentLayoutDensity::Compact.inter_turn_gap_px()
                < AgentLayoutDensity::Balanced.inter_turn_gap_px()
        );
        assert!(
            AgentLayoutDensity::Balanced.inter_turn_gap_px()
                < AgentLayoutDensity::Comfortable.inter_turn_gap_px()
        );
        assert!(
            AgentLayoutDensity::Compact.intra_turn_gap_px()
                < AgentLayoutDensity::Balanced.intra_turn_gap_px()
        );
        assert!(
            AgentLayoutDensity::Balanced.intra_turn_gap_px()
                < AgentLayoutDensity::Comfortable.intra_turn_gap_px()
        );
        assert!(
            AgentLayoutDensity::Compact.message_pad_y_px()
                < AgentLayoutDensity::Balanced.message_pad_y_px()
        );
        assert!(
            AgentLayoutDensity::Balanced.message_pad_y_px()
                < AgentLayoutDensity::Comfortable.message_pad_y_px()
        );
    }

    #[test]
    fn sanitized_clamps_ranges_handles_non_finite_and_trims_strings() {
        let low = AgentSurfaceConfig {
            prose_font_scale: 0.1,
            code_font_scale: f32::NAN,
            thinking_max_height_px: 10,
            shell_cmd_preview_lines: 0,
            shell_output_preview_lines: 0,
            status_line_separator: "   ".to_string(),
            dark_surface_theme: "".to_string(),
            light_surface_theme: "  paper  ".to_string(),
            ..AgentSurfaceConfig::default()
        }
        .sanitized();

        assert_eq!(low.prose_font_scale, MIN_PROSE_FONT_SCALE);
        assert_eq!(low.code_font_scale, 1.0);
        assert_eq!(low.thinking_max_height_px, MIN_THINKING_MAX_HEIGHT_PX);
        assert_eq!(low.shell_cmd_preview_lines, MIN_SHELL_CMD_PREVIEW_LINES);
        assert_eq!(
            low.shell_output_preview_lines,
            MIN_SHELL_OUTPUT_PREVIEW_LINES
        );
        assert_eq!(low.status_line_separator, "Dot");
        assert_eq!(low.dark_surface_theme, "titanium");
        assert_eq!(low.light_surface_theme, "paper");

        let high = AgentSurfaceConfig {
            prose_font_scale: 9.0,
            code_font_scale: 5.0,
            thinking_max_height_px: 9999,
            shell_cmd_preview_lines: 500,
            shell_output_preview_lines: 500,
            ..AgentSurfaceConfig::default()
        }
        .sanitized();

        assert_eq!(high.prose_font_scale, MAX_PROSE_FONT_SCALE);
        assert_eq!(high.code_font_scale, MAX_CODE_FONT_SCALE);
        assert_eq!(high.thinking_max_height_px, MAX_THINKING_MAX_HEIGHT_PX);
        assert_eq!(high.shell_cmd_preview_lines, MAX_SHELL_CMD_PREVIEW_LINES);
        assert_eq!(
            high.shell_output_preview_lines,
            MAX_SHELL_OUTPUT_PREVIEW_LINES
        );
    }

    #[test]
    fn default_surface_roundtrips_through_default_pi_appearance_without_drift() {
        let mut cfg = AgentSurfaceConfig::default();
        let before = cfg.clone();
        cfg.apply_from_pi_appearance(&PiAppearanceSettings::default());
        assert_eq!(cfg, before);
        assert_eq!(cfg.preset, Some(AgentSurfacePreset::TernMinimal));
        assert_eq!(cfg.matching_preset(), Some(AgentSurfacePreset::TernMinimal));
    }

    #[test]
    fn bidirectional_sync_with_pi_appearance_roundtrips_cleanly() {
        let mut surface = AgentSurfacePreset::StudioRich.to_config();
        surface.dark_surface_theme = "nord".to_string();
        surface.light_surface_theme = "solarized".to_string();
        surface.color_blind_mode = true;
        surface.transparent_status_line = true;
        surface.segments.show_hook_status = true;
        surface.motion = AgentMotionMode::Reduced;
        surface.large_headings = false;
        surface.render_mermaid = false;
        surface.shell_syntax_highlight = false;

        let mut pi = PiAppearanceSettings::default();
        surface.sync_to_pi_appearance(&mut pi);

        assert_eq!(pi.dark_theme, "nord");
        assert_eq!(pi.light_theme, "solarized");
        assert!(pi.color_blind_mode);
        assert_eq!(pi.composer_shape, "Status Band (Default)");
        assert!(pi.generation_rate);
        assert_eq!(pi.status_line_preset, "Detailed");
        assert_eq!(pi.status_line_separator, "Thin chevron");
        assert_eq!(pi.context_reactive_line, "Top Bar");
        assert!(pi.transparent_status_line);
        assert!(pi.show_hook_status);
        assert!(!pi.large_headings);
        assert!(!pi.render_mermaid);
        assert!(!pi.tight_layout);
        assert_eq!(pi.motion, "Reduced");
        assert!(!pi.hide_tool_activity);
        assert!(pi.show_token_usage);
        assert!(pi.show_turn_time);
        assert!(!pi.shell_visualization);

        // Now modify PiAppearanceSettings and pull back into a fresh surface config
        pi.composer_shape = "Minimal Bar".to_string();
        pi.tight_layout = true;
        pi.hide_tool_activity = true;
        pi.motion = "Off".to_string();
        pi.context_reactive_line = "Meter Only".to_string();
        pi.show_hook_status = false;

        let mut synced_back = AgentSurfaceConfig::default();
        synced_back.apply_from_pi_appearance(&pi);
        assert_eq!(synced_back.dark_surface_theme, "nord");
        assert_eq!(synced_back.light_surface_theme, "solarized");
        assert!(synced_back.color_blind_mode);
        assert_eq!(synced_back.composer_shape, AgentComposerShape::MinimalBar);
        assert_eq!(synced_back.density, AgentLayoutDensity::Compact);
        assert_eq!(synced_back.tool_display_mode, AgentToolDisplayMode::Hidden);
        assert_eq!(synced_back.motion, AgentMotionMode::Off);
        assert_eq!(
            synced_back.context_reactive_line,
            AgentContextLineMode::MeterOnly
        );
        assert!(!synced_back.segments.show_hook_status);
        assert!(!synced_back.shell_syntax_highlight);
        assert_eq!(synced_back.preset, None);

        // Turning hide_tool_activity / tight_layout back off restores non-hidden / balanced defaults
        pi.tight_layout = false;
        pi.hide_tool_activity = false;
        synced_back.apply_from_pi_appearance(&pi);
        assert_eq!(synced_back.density, AgentLayoutDensity::Balanced);
        assert_eq!(
            synced_back.tool_display_mode,
            AgentToolDisplayMode::TernInline
        );
    }

    #[test]
    fn applying_layouts_preserves_themes_and_matches_without_a_saved_tag() {
        let mut cfg = AgentSurfaceConfig {
            dark_surface_theme: "midnight".into(),
            light_surface_theme: "paper".into(),
            backdrop_tint: 35,
            ..AgentSurfaceConfig::default()
        };
        for &preset in AgentSurfacePreset::ALL {
            cfg.apply_preset(preset);
            cfg.sanitize();
            assert_eq!(cfg.dark_surface_theme, "midnight");
            assert_eq!(cfg.light_surface_theme, "paper");
            assert_eq!(cfg.backdrop_tint, 35);
            assert_eq!(cfg.preset, Some(preset));
            cfg.preset = None;
            assert_eq!(cfg.matching_preset(), Some(preset));
            cfg.diff_line_numbers = !cfg.diff_line_numbers;
            assert_eq!(cfg.matching_preset(), None);
        }
    }

    #[test]
    fn backdrop_tint_is_native_only_and_bounded() {
        let mut cfg = AgentSurfaceConfig::default();
        assert_eq!(cfg.backdrop_tint, 0);
        cfg.backdrop_tint = 255;
        cfg.sanitize();
        assert_eq!(cfg.backdrop_tint, 100);
        cfg.apply_from_pi_appearance(&PiAppearanceSettings::default());
        assert_eq!(cfg.backdrop_tint, 100);
    }

    #[test]
    fn apply_preset_replaces_customized_fields() {
        let mut cfg = AgentSurfaceConfig {
            preset: None,
            header_style: AgentHeaderStyle::Hidden,
            diff_style: AgentDiffStyle::Split,
            ..AgentSurfaceConfig::default()
        };

        cfg.apply_preset(AgentSurfacePreset::CompactDense);
        assert_eq!(cfg, AgentSurfacePreset::CompactDense.to_config());
    }

    #[test]
    fn serde_roundtrip_and_legacy_app_settings_backwards_compatibility() {
        // Legacy AppSettings JSON with no `agent_surface` field loads cleanly with TernMinimal defaults.
        let legacy_json = r#"{"m3_theme":"baseline","theme_id":"tokyo-night-glass","font_size":14.0}"#;
        let mut parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("legacy AppSettings JSON");
        parsed.clamp();
        assert_eq!(parsed.agent_surface, AgentSurfaceConfig::default());

        // Partial agent_surface JSON populates missing fields with defaults and clamps invalid values.
        let partial_json = r#"{
            "agent_surface": {
                "header_style": "hidden",
                "prose_font_scale": 9.5,
                "segments": { "show_hook_status": true }
            }
        }"#;
        let mut partial: AppSettings =
            serde_json::from_str(partial_json).expect("partial agent_surface JSON");
        partial.clamp();
        assert_eq!(partial.agent_surface.header_style, AgentHeaderStyle::Hidden);
        assert_eq!(partial.agent_surface.prose_font_scale, MAX_PROSE_FONT_SCALE);
        assert!(partial.agent_surface.segments.show_hook_status);
        assert!(partial.agent_surface.segments.show_model_pill);
        assert_eq!(
            partial.agent_surface.composer_shape,
            AgentComposerShape::FloatingPill
        );

        // Full JSON roundtrip preserves every preset cleanly.
        for preset in AgentSurfacePreset::ALL {
            let mut cfg = preset.to_config();
            cfg.backdrop_tint = 60;
            let raw = serde_json::to_string(&cfg).expect("serialize AgentSurfaceConfig");
            let back: AgentSurfaceConfig =
                serde_json::from_str(&raw).expect("deserialize AgentSurfaceConfig");
            assert_eq!(back, cfg);
        }
    }
}
