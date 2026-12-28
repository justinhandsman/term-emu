use crate::actions::{SHORTCUT_DEFS, effective_binding, format_keystroke_display};
use crate::agent_canvas::{
    effort_index_for_ratio, effort_slider_ratio_from_x, render_ambient_agent_backdrop,
    render_animated_theme_gradient_line, render_sailry_effort_track, render_streaming_shimmer_bar,
    thinking_effort_colors,
};
use crate::agent_pane::infer_provider_meta;
use crate::motion::{nav_spring, sample_enter, slider_spring, spring_f32};
use crate::provider_assets::render_provider_svg;
use crate::shell::{ShellView, UpdateState};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, DesignSchema, THEME_PACKS, ThemeCategory, ThemePack,
    bubble_composer_shadows, floating_shadows, mix_hsla, px, rgb_hex, theme_pack_by_id,
    top_dock_shadows,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, CursorStyle, DragMoveEvent, EmptyView, Entity,
    FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, canvas,
    div,
};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

#[derive(Clone, Copy)]
struct SettingsThinkingSliderDrag;

fn settings_slider_anim_phase(window: &mut Window, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 0.0;
    }
    static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
    let elapsed = EPOCH.elapsed().as_secs_f32();
    window.request_animation_frame();
    (elapsed * 1.1) % (std::f32::consts::TAU * 16.0)
}
use term_core::{
    AccentPreset, AgentBackdropStyle, AgentChatStyle, AgentComposerLayout, AgentComposerShape,
    AgentContextBarStyle, AgentDensity, AgentDiffViewStyle, AgentFontStyle, AgentHeroStyle,
    AgentInterfaceMode, AgentIsolationMode, AgentKind, AgentOpenPlacement, AgentPermissionMode,
    AgentSandboxMode, AgentStatusBarStyle, AgentSubagentDockStyle, AgentThinkingStyle,
    AgentToolDisplay, AgentToolVisualStyle, AgentTranscriptWidth, AgentUserBubbleStyle,
    AppSettings, AppearanceMode, BellBehavior,
    CloseOnExit, ColorAdjustments, CursorStyleSetting, DEFAULT_SEMANTIC_ESCAPE_CHARS,
    EPHEMERAL_SANDBOX_INSTALL_CMD, EditorKeymap, LAYERFS_INSTALL_CMD, LayoutMode,
    NOTIFICATION_SOUNDS, OMP_PROVIDERS, OmpConfigEntry, OmpProviderCategory,
    OmpProviderConnectionState, OmpValueType, PaneId, PromptClockStyle, PromptColorScheme,
    PromptDirectoryStyle, PromptFill, PromptFrame, PromptGitStyle, PromptPreset, PromptSegment,
    PromptSeparator, PromptShape, ProviderSupportLevel, RailSide, ScrollbarVisibility, UiDensity,
    WindowMaterial, all_provider_settings_mappings, build_isolation_mcp_servers,
    default_settings_path, discover_mcp_servers_with_enabled, play_notification_sound,
    resolve_agent_binary, resolve_notify_binary_path, resolve_omp_binary,
};

const CURATED_MONO_FONTS: &[&str] = &[
    "Geist Mono",
    "JetBrains Mono",
    "SF Mono",
    "Menlo",
    "Fira Code",
    "Cascadia Code",
    "MesloLGS NF",
    "Iosevka",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentSettingsTab {
    #[default]
    Chat,
    Appearance,
    Providers,
    Compaction,
    Isolation,
    AllOmp,
}

impl AgentSettingsTab {
    pub const ALL: &[Self] = &[
        Self::Chat,
        Self::Appearance,
        Self::Providers,
        Self::Compaction,
        Self::Isolation,
        Self::AllOmp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat & General",
            Self::Appearance => "Appearance",
            Self::Providers => "Models & Providers",
            Self::Compaction => "Compaction",
            Self::Isolation => "Tools & Isolation",
            Self::AllOmp => "All OMP",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Chat => IconName::MessageCircle,
            Self::Appearance => IconName::Palette,
            Self::Providers => IconName::Cpu,
            Self::Compaction => IconName::Gauge,
            Self::Isolation => IconName::Layers,
            Self::AllOmp => IconName::Settings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Terminal,
    Agent,
    FilesAndViewer,
    Notifications,
    Keyboard,
    Sessions,
}

impl SettingsCategory {
    pub const ALL: &[Self] = &[
        Self::Appearance,
        Self::Terminal,
        Self::Agent,
        Self::FilesAndViewer,
        Self::Notifications,
        Self::Keyboard,
        Self::Sessions,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Terminal => 1,
            Self::Agent => 2,
            Self::FilesAndViewer => 3,
            Self::Notifications => 4,
            Self::Keyboard => 5,
            Self::Sessions => 6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Agent => "Agent",
            Self::FilesAndViewer => "Files & Editor",
            Self::Notifications => "Notifications",
            Self::Keyboard => "Keyboard",
            Self::Sessions => "Sessions",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Layouts, visual presets, color schemes, accent, and calibration.",
            Self::Terminal => "Typography, Native Prompt Studio, cursor, links, and shell defaults.",
            Self::Agent => "Chat style, folding, Agent appearance, models & providers, compaction, and LayerFS isolation.",
            Self::FilesAndViewer => "Explorer sidebar and built-in code editor behavior.",
            Self::Notifications => "Agent lifecycle hooks, floating toasts, macOS banners, and sounds.",
            Self::Keyboard => "Click any shortcut to customize keybindings live across all 8 layouts.",
            Self::Sessions => "Session restore, updates, and settings.json configuration.",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::SquareTerminal,
            Self::Agent => IconName::Cpu,
            Self::FilesAndViewer => IconName::FileCode,
            Self::Notifications => IconName::Bell,
            Self::Keyboard => IconName::Keyboard,
            Self::Sessions => IconName::Layers,
        }
    }

    pub fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Appearance => "⌘1",
            Self::Terminal => "⌘2",
            Self::Agent => "⌘3",
            Self::FilesAndViewer => "⌘4",
            Self::Notifications => "⌘5",
            Self::Keyboard => "⌘6",
            Self::Sessions => "⌘7",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeFilter {
    #[default]
    All,
    Category(ThemeCategory),
}

impl ThemeFilter {
    const ALL_FILTERS: &[Self] = &[
        Self::All,
        Self::Category(ThemeCategory::Glass),
        Self::Category(ThemeCategory::Midnight),
        Self::Category(ThemeCategory::WarmCraft),
        Self::Category(ThemeCategory::Vivid),
        Self::Category(ThemeCategory::Daylight),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Category(c) => match c {
                ThemeCategory::Glass => "Glass",
                ThemeCategory::Midnight => "Midnight",
                ThemeCategory::WarmCraft => "Warm",
                ThemeCategory::Vivid => "Vivid",
                ThemeCategory::Daylight => "Light",
            },
        }
    }

    pub fn matches(self, cat: ThemeCategory) -> bool {
        match self {
            Self::All => true,
            Self::Category(c) => c == cat,
        }
    }
}

/// Retained `gpui_kit::component` form state owned by `ShellView` (never recreated in `render`).
pub struct SettingsControls {
    pub content_scroll: ScrollHandle,
    pub search_input: Entity<InputState>,
    pub font_family_input: Entity<InputState>,
    pub default_shell_input: Entity<InputState>,
    pub startup_dir_input: Entity<InputState>,
    pub semantic_chars_input: Entity<InputState>,
    pub prompt_glyph_input: Entity<InputState>,
    pub shortcut_search_input: Entity<InputState>,
    pub window_opacity: Entity<SliderState>,
    pub pane_opacity: Entity<SliderState>,
    pub unfocused_opacity: Entity<SliderState>,
    pub chrome_contrast: Entity<SliderState>,
    pub pane_radius: Entity<SliderState>,
    pub pane_padding: Entity<SliderState>,
    pub pane_padding_y: Entity<SliderState>,
    pub pane_margin: Entity<SliderState>,
    pub brightness: Entity<SliderState>,
    pub contrast: Entity<SliderState>,
    pub gamma: Entity<SliderState>,
    pub saturation: Entity<SliderState>,
    pub vibrance: Entity<SliderState>,
    pub warmth: Entity<SliderState>,
    pub font_size: Entity<SliderState>,
    pub line_height: Entity<SliderState>,
    pub scroll_speed: Entity<SliderState>,
    pub viewer_font_size: Entity<SliderState>,
    pub app_zoom: Entity<SliderState>,
    pub agent_thought_lines: Entity<SliderState>,
    pub agent_visible_turns: Entity<SliderState>,
    pub agent_font_size: Entity<SliderState>,
    pub agent_line_height: Entity<SliderState>,
    pub agent_composer_radius: Entity<SliderState>,
    pub agent_omp_binary_input: Entity<InputState>,
    pub agent_claude_binary_input: Entity<InputState>,
    pub agent_antigravity_binary_input: Entity<InputState>,
    pub agent_codex_binary_input: Entity<InputState>,
    pub agent_pi_binary_input: Entity<InputState>,
    pub agent_layerfs_store_input: Entity<InputState>,
    pub omp_compact_threshold: Entity<SliderState>,
    pub omp_compact_reserve: Entity<SliderState>,
    pub omp_compact_keep: Entity<SliderState>,
    pub omp_retry_max: Entity<SliderState>,
    pub omp_retry_delay_ms: Entity<SliderState>,
    pub omp_task_concurrency: Entity<SliderState>,
    pub omp_all_search_input: Entity<InputState>,
    pub omp_all_edit_input: Entity<InputState>,
    pub omp_provider_search_input: Entity<InputState>,
    syncing: bool,
    _subscriptions: Vec<Subscription>,
}

fn make_slider(
    min: f32,
    max: f32,
    step: f32,
    val: f32,
    cx: &mut Context<ShellView>,
) -> Entity<SliderState> {
    cx.new(|_| {
        SliderState::new()
            .min(min)
            .max(max)
            .step(step)
            .default_value(val.clamp(min, max))
    })
}

fn make_input(
    placeholder: &'static str,
    initial_value: &str,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Entity<InputState> {
    let entity = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    if !initial_value.is_empty() {
        let v = initial_value.to_string();
        entity.update(cx, |inp, cx| inp.set_value(v, window, cx));
    }
    entity
}

impl SettingsControls {
    pub fn new(initial: &AppSettings, window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let search_input = make_input("Search settings…", "", window, cx);
        let font_family_input = make_input("Font family (e.g. JetBrains Mono)", &initial.font_family, window, cx);
        let default_shell_input = make_input(
            "Auto ($SHELL / /bin/zsh)",
            initial.default_shell.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let startup_dir_input = make_input(
            "Current folder (or e.g. ~/Projects)",
            &initial.startup_directory,
            window,
            cx,
        );
        let semantic_chars_input = make_input(
            DEFAULT_SEMANTIC_ESCAPE_CHARS,
            &initial.semantic_escape_chars,
            window,
            cx,
        );
        let prompt_glyph_input = make_input(
            "Default (❯)",
            &initial.prompt.custom_prompt_glyph,
            window,
            cx,
        );
        let shortcut_search_input = make_input("Filter shortcuts by command or key…", "", window, cx);
        let agent_omp_binary_input = make_input(
            "Auto-detect `omp` on PATH",
            initial.agent_omp_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let agent_claude_binary_input = make_input(
            "Auto-detect `claude` on PATH",
            initial.agent_claude_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let agent_antigravity_binary_input = make_input(
            "Auto-detect `agy` on PATH",
            initial.agent_antigravity_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let agent_codex_binary_input = make_input(
            "Auto-detect `codex` on PATH",
            initial.agent_codex_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let agent_pi_binary_input = make_input(
            "Auto-detect `pi` on PATH",
            initial.agent_pi_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
        let agent_layerfs_store_input =
            make_input("termemu", &initial.agent_layerfs_store, window, cx);
        let omp_all_search_input =
            make_input("Filter all OMP keys & descriptions…", "", window, cx);
        let omp_all_edit_input = make_input("Value (Enter to save)", "", window, cx);
        let omp_provider_search_input =
            make_input("Search providers or env vars…", "", window, cx);

        let window_opacity = make_slider(0.25, 1.0, 0.01, initial.window_opacity, cx);
        let pane_opacity = make_slider(0.25, 1.0, 0.01, initial.pane_opacity, cx);
        let unfocused_opacity = make_slider(0.55, 1.0, 0.01, initial.unfocused_pane_opacity, cx);
        let chrome_contrast = make_slider(0.70, 1.40, 0.05, initial.chrome_contrast, cx);
        let pane_radius = make_slider(0.0, 20.0, 1.0, initial.pane_radius, cx);
        let pane_padding = make_slider(4.0, 24.0, 1.0, initial.pane_padding, cx);
        let pane_padding_y = make_slider(4.0, 24.0, 1.0, initial.pane_padding_y, cx);
        let pane_margin = make_slider(0.0, 18.0, 1.0, initial.pane_margin, cx);
        let brightness = make_slider(-0.20, 0.20, 0.01, initial.color_adjustments.brightness, cx);
        let contrast = make_slider(-0.20, 0.30, 0.01, initial.color_adjustments.contrast, cx);
        let gamma = make_slider(0.80, 1.25, 0.01, initial.color_adjustments.gamma, cx);
        let saturation = make_slider(-0.40, 0.40, 0.01, initial.color_adjustments.saturation, cx);
        let vibrance = make_slider(-0.30, 0.40, 0.01, initial.color_adjustments.vibrance, cx);
        let warmth = make_slider(-0.30, 0.30, 0.01, initial.color_adjustments.warmth, cx);
        let font_size = make_slider(10.0, 22.0, 0.5, initial.font_size, cx);
        let line_height = make_slider(1.05, 1.70, 0.02, initial.line_height_multiplier, cx);
        let scroll_speed = make_slider(50.0, 250.0, 10.0, initial.scroll_speed_percent as f32, cx);
        let viewer_font_size = make_slider(10.0, 18.0, 0.5, initial.viewer_font_size, cx);
        let app_zoom = make_slider(0.80, 1.30, 0.02, initial.app_zoom, cx);
        let agent_thought_lines = make_slider(1.0, 12.0, 1.0, initial.agent_thought_lines as f32, cx);
        let agent_visible_turns = make_slider(2.0, 100.0, 2.0, initial.agent_visible_turns as f32, cx);
        let agent_font_size = make_slider(11.5, 16.5, 0.5, initial.agent_font_size, cx);
        let agent_line_height = make_slider(1.25, 1.85, 0.05, initial.agent_line_height, cx);
        let agent_composer_radius = make_slider(0.0, 28.0, 2.0, initial.agent_composer_radius, cx);
        let omp_compact_threshold = make_slider(15.0, 95.0, 1.0, 40.0, cx);
        let omp_compact_reserve = make_slider(2_048.0, 131_072.0, 2_048.0, 16_384.0, cx);
        let omp_compact_keep = make_slider(2_048.0, 131_072.0, 2_048.0, 20_480.0, cx);
        let omp_retry_max = make_slider(0.0, 12.0, 1.0, 3.0, cx);
        let omp_retry_delay_ms = make_slider(250.0, 30_000.0, 250.0, 2_000.0, cx);
        let omp_task_concurrency = make_slider(1.0, 64.0, 1.0, 32.0, cx);

        let mut subs = Vec::new();

        subs.push(cx.subscribe(&search_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = state.read(cx).value().to_string();
                if this.settings_search_query != q {
                    this.settings_search_query = q;
                    cx.notify();
                }
            }
        }));
        subs.push(cx.subscribe(&shortcut_search_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = state.read(cx).value().to_string();
                if this.shortcut_search_query != q {
                    this.shortcut_search_query = q;
                    cx.notify();
                }
            }
        }));
        subs.push(cx.subscribe(&font_family_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let val = state.read(cx).value().trim().to_string();
                if !val.is_empty() && cx.global::<AppThemeState>().settings.font_family != val {
                    this.mutate_settings(|s| s.font_family = val, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&default_shell_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.default_shell != next {
                    this.mutate_settings(|s| s.default_shell = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&startup_dir_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let val = state.read(cx).value().trim().to_string();
                if cx.global::<AppThemeState>().settings.startup_directory != val {
                    this.mutate_settings(|s| s.startup_directory = val, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&semantic_chars_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let val = state.read(cx).value().to_string();
                if cx.global::<AppThemeState>().settings.semantic_escape_chars != val {
                    this.mutate_settings(|s| s.semantic_escape_chars = val, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&prompt_glyph_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let val = state.read(cx).value().trim().chars().take(8).collect::<String>();
                if cx.global::<AppThemeState>().settings.prompt.custom_prompt_glyph != val {
                    this.mutate_settings(|s| s.prompt.custom_prompt_glyph = val, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_omp_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_omp_binary != next {
                    this.mutate_settings(|s| s.agent_omp_binary = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_claude_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_claude_binary != next {
                    this.mutate_settings(|s| s.agent_claude_binary = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_antigravity_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_antigravity_binary != next {
                    this.mutate_settings(|s| s.agent_antigravity_binary = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_codex_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_codex_binary != next {
                    this.mutate_settings(|s| s.agent_codex_binary = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_pi_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_pi_binary != next {
                    this.mutate_settings(|s| s.agent_pi_binary = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&agent_layerfs_store_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = if raw.is_empty() {
                    if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        "termemu".to_string()
                    } else {
                        return;
                    }
                } else {
                    raw
                };
                if cx.global::<AppThemeState>().settings.agent_layerfs_store != next {
                    this.mutate_settings(|s| s.agent_layerfs_store = next, cx);
                }
            }
        }));
        subs.push(cx.subscribe(&omp_all_search_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = state.read(cx).value().to_string();
                if this.omp_all_search_query != q {
                    this.omp_all_search_query = q;
                    cx.notify();
                }
            }
        }));
        subs.push(cx.subscribe(&omp_all_edit_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. })
                && let Some(key) = this.omp_all_editing_key.clone()
            {
                let val = state.read(cx).value().to_string();
                this.set_omp_dynamic_setting(key, val, cx);
            }
        }));
        subs.push(cx.subscribe(&omp_provider_search_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = state.read(cx).value().to_string();
                if this.omp_provider_search_query != q {
                    this.omp_provider_search_query = q;
                    cx.notify();
                }
            }
        }));

        macro_rules! bind_slider {
            ($entity:expr, $apply:expr) => {
                subs.push(cx.subscribe(&$entity, |this, _, ev: &SliderEvent, cx| {
                    if this.settings_controls.syncing {
                        return;
                    }
                    let (SliderEvent::Change(val) | SliderEvent::Release(val)) = ev;
                    let v = val.end();
                    let persist = matches!(ev, SliderEvent::Release(_));
                    this.mutate_settings_ex(persist, move |s| ($apply)(s, v), cx);
                }));
            };
        }

        bind_slider!(window_opacity, |s: &mut AppSettings, v| s.window_opacity = v);
        bind_slider!(pane_opacity, |s: &mut AppSettings, v| s.pane_opacity = v);
        bind_slider!(unfocused_opacity, |s: &mut AppSettings, v| s.unfocused_pane_opacity = v);
        bind_slider!(chrome_contrast, |s: &mut AppSettings, v| s.chrome_contrast = v);
        bind_slider!(pane_radius, |s: &mut AppSettings, v| s.pane_radius = v);
        bind_slider!(pane_padding, |s: &mut AppSettings, v| s.pane_padding = v);
        bind_slider!(pane_padding_y, |s: &mut AppSettings, v| s.pane_padding_y = v);
        bind_slider!(pane_margin, |s: &mut AppSettings, v| s.pane_margin = v);
        bind_slider!(brightness, |s: &mut AppSettings, v| s.color_adjustments.brightness = v);
        bind_slider!(contrast, |s: &mut AppSettings, v| s.color_adjustments.contrast = v);
        bind_slider!(gamma, |s: &mut AppSettings, v| s.color_adjustments.gamma = v);
        bind_slider!(saturation, |s: &mut AppSettings, v| s.color_adjustments.saturation = v);
        bind_slider!(vibrance, |s: &mut AppSettings, v| s.color_adjustments.vibrance = v);
        bind_slider!(warmth, |s: &mut AppSettings, v| s.color_adjustments.warmth = v);
        bind_slider!(font_size, |s: &mut AppSettings, v| s.font_size = v);
        bind_slider!(line_height, |s: &mut AppSettings, v| s.line_height_multiplier = v);
        bind_slider!(scroll_speed, |s: &mut AppSettings, v: f32| {
            s.scroll_speed_percent = v.round().clamp(50.0, 250.0) as u16;
        });
        bind_slider!(viewer_font_size, |s: &mut AppSettings, v| s.viewer_font_size = v);
        bind_slider!(app_zoom, |s: &mut AppSettings, v| s.app_zoom = v);
        bind_slider!(agent_thought_lines, |s: &mut AppSettings, v: f32| {
            s.agent_thought_lines = v.round().clamp(1.0, 12.0) as u8;
        });
        bind_slider!(agent_visible_turns, |s: &mut AppSettings, v: f32| {
            s.agent_visible_turns = v.round().clamp(2.0, 100.0) as u16;
        });
        bind_slider!(agent_font_size, |s: &mut AppSettings, v: f32| {
            s.agent_font_size = (v * 2.0).round() / 2.0;
        });
        bind_slider!(agent_line_height, |s: &mut AppSettings, v: f32| {
            s.agent_line_height = ((v * 20.0).round() / 20.0).clamp(1.25, 1.85);
        });
        bind_slider!(agent_composer_radius, |s: &mut AppSettings, v: f32| {
            s.agent_composer_radius = v.round().clamp(0.0, 28.0);
        });

        macro_rules! bind_omp_slider {
            ($entity:expr, $key:expr, $label:expr, $min:expr, $max:expr) => {
                subs.push(cx.subscribe(&$entity, |this, _, ev: &SliderEvent, cx| {
                    if this.settings_controls.syncing {
                        return;
                    }
                    let (SliderEvent::Change(val) | SliderEvent::Release(val)) = ev;
                    let n = val.end().round().clamp($min, $max) as u32;
                    let val_str = n.to_string();
                    if matches!(ev, SliderEvent::Release(_)) {
                        this.set_omp_setting($key, val_str, $label, cx);
                    } else {
                        this.apply_omp_optimistic($key, &val_str);
                        cx.notify();
                    }
                }));
            };
        }

        bind_omp_slider!(
            omp_compact_threshold,
            "compaction.thresholdPercent",
            "Compaction threshold",
            15.0,
            95.0
        );
        bind_omp_slider!(
            omp_compact_reserve,
            "compaction.reserveTokens",
            "Reserve tokens",
            2_048.0,
            131_072.0
        );
        bind_omp_slider!(
            omp_compact_keep,
            "compaction.keepRecentTokens",
            "Keep recent tokens",
            2_048.0,
            131_072.0
        );
        bind_omp_slider!(omp_retry_max, "retry.maxRetries", "Max retries", 0.0, 12.0);
        bind_omp_slider!(
            omp_retry_delay_ms,
            "retry.baseDelayMs",
            "Retry base delay",
            250.0,
            30_000.0
        );
        bind_omp_slider!(
            omp_task_concurrency,
            "task.maxConcurrency",
            "Subagent concurrency",
            1.0,
            64.0
        );

        Self {
            content_scroll: ScrollHandle::new(),
            search_input,
            font_family_input,
            default_shell_input,
            startup_dir_input,
            semantic_chars_input,
            prompt_glyph_input,
            shortcut_search_input,
            window_opacity,
            pane_opacity,
            unfocused_opacity,
            chrome_contrast,
            pane_radius,
            pane_padding,
            pane_padding_y,
            pane_margin,
            brightness,
            contrast,
            gamma,
            saturation,
            vibrance,
            warmth,
            font_size,
            line_height,
            scroll_speed,
            viewer_font_size,
            app_zoom,
            agent_thought_lines,
            agent_visible_turns,
            agent_font_size,
            agent_line_height,
            agent_composer_radius,
            agent_omp_binary_input,
            agent_claude_binary_input,
            agent_antigravity_binary_input,
            agent_codex_binary_input,
            agent_pi_binary_input,
            agent_layerfs_store_input,
            omp_compact_threshold,
            omp_compact_reserve,
            omp_compact_keep,
            omp_retry_max,
            omp_retry_delay_ms,
            omp_task_concurrency,
            omp_all_search_input,
            omp_all_edit_input,
            omp_provider_search_input,
            syncing: false,
            _subscriptions: subs,
        }
    }

    pub fn sync_from_settings(
        &mut self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.syncing = true;
        macro_rules! set_val {
            ($entity:expr, $v:expr) => {
                $entity.update(cx, |s, cx| {
                    s.set_value(SliderValue::Single($v), window, cx);
                });
            };
        }
        macro_rules! set_text {
            ($entity:expr, $v:expr) => {
                let target = $v.to_string();
                $entity.update(cx, |inp, cx| {
                    if inp.value().as_ref() != target.as_str() {
                        inp.set_value(target, window, cx);
                    }
                });
            };
        }
        set_val!(self.window_opacity, settings.window_opacity);
        set_val!(self.pane_opacity, settings.pane_opacity);
        set_val!(self.unfocused_opacity, settings.unfocused_pane_opacity);
        set_val!(self.chrome_contrast, settings.chrome_contrast);
        set_val!(self.pane_radius, settings.pane_radius);
        set_val!(self.pane_padding, settings.pane_padding);
        set_val!(self.pane_padding_y, settings.pane_padding_y);
        set_val!(self.pane_margin, settings.pane_margin);
        set_val!(self.brightness, settings.color_adjustments.brightness);
        set_val!(self.contrast, settings.color_adjustments.contrast);
        set_val!(self.gamma, settings.color_adjustments.gamma);
        set_val!(self.saturation, settings.color_adjustments.saturation);
        set_val!(self.vibrance, settings.color_adjustments.vibrance);
        set_val!(self.warmth, settings.color_adjustments.warmth);
        set_val!(self.font_size, settings.font_size);
        set_val!(self.line_height, settings.line_height_multiplier);
        set_val!(self.scroll_speed, settings.scroll_speed_percent as f32);
        set_val!(self.viewer_font_size, settings.viewer_font_size);
        set_val!(self.app_zoom, settings.app_zoom);
        set_val!(self.agent_thought_lines, settings.agent_thought_lines as f32);
        set_val!(self.agent_visible_turns, settings.agent_visible_turns as f32);
        set_val!(self.agent_font_size, settings.agent_font_size);
        set_val!(self.agent_line_height, settings.agent_line_height);
        set_val!(self.agent_composer_radius, settings.agent_composer_radius);
        set_text!(self.font_family_input, &settings.font_family);
        set_text!(
            self.default_shell_input,
            settings.default_shell.as_deref().unwrap_or("")
        );
        set_text!(self.startup_dir_input, &settings.startup_directory);
        set_text!(self.semantic_chars_input, &settings.semantic_escape_chars);
        set_text!(self.prompt_glyph_input, &settings.prompt.custom_prompt_glyph);
        set_text!(
            self.agent_omp_binary_input,
            settings.agent_omp_binary.as_deref().unwrap_or("")
        );
        set_text!(
            self.agent_claude_binary_input,
            settings.agent_claude_binary.as_deref().unwrap_or("")
        );
        set_text!(
            self.agent_antigravity_binary_input,
            settings.agent_antigravity_binary.as_deref().unwrap_or("")
        );
        set_text!(
            self.agent_codex_binary_input,
            settings.agent_codex_binary.as_deref().unwrap_or("")
        );
        set_text!(
            self.agent_pi_binary_input,
            settings.agent_pi_binary.as_deref().unwrap_or("")
        );
        set_text!(self.agent_layerfs_store_input, &settings.agent_layerfs_store);
        self.syncing = false;
    }

    pub fn sync_omp_from_config(
        &mut self,
        cfg: &term_core::OmpLiveConfig,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.syncing = true;
        macro_rules! set_val {
            ($entity:expr, $v:expr) => {
                $entity.update(cx, |s, cx| {
                    s.set_value(SliderValue::Single($v), window, cx);
                });
            };
        }
        set_val!(
            self.omp_compact_threshold,
            cfg.compaction_threshold_percent as f32
        );
        set_val!(
            self.omp_compact_reserve,
            cfg.compaction_reserve_tokens as f32
        );
        set_val!(
            self.omp_compact_keep,
            cfg.compaction_keep_recent_tokens as f32
        );
        set_val!(self.omp_retry_max, cfg.retry_max_retries as f32);
        set_val!(self.omp_retry_delay_ms, cfg.retry_base_delay_ms as f32);
        set_val!(self.omp_task_concurrency, cfg.task_max_concurrency as f32);
        self.syncing = false;
    }
}

/// Renders Settings as a full-page native workspace view with:
/// Translucent glass card surface matching TermEmu's active theme & LiquidGlass / Clear / Solid
/// window material so Settings feels native and cohesive with the Agent & Rail surfaces.
fn settings_glass_card_bg(tokens: &crate::theme::ThemeTokens) -> Hsla {
    let base = mix_hsla(tokens.pane_bg, tokens.pill_bg, 0.30);
    let lifted = mix_hsla(
        base,
        if tokens.is_dark {
            Hsla::white()
        } else {
            Hsla::black()
        },
        if tokens.is_dark { 0.032 } else { 0.018 },
    );
    if tokens.pane_bg.a >= 0.99 {
        lifted.opacity(1.0)
    } else {
        lifted.opacity((tokens.pane_bg.a * 0.72).clamp(0.32, 0.76))
    }
}

fn settings_recessed_bg(tokens: &crate::theme::ThemeTokens) -> Hsla {
    if tokens.is_dark {
        Hsla::white().opacity(0.036)
    } else {
        Hsla::black().opacity(0.030)
    }
}

/// Cohesive macOS LiquidGlass Settings view matching TermEmu's Rail, Float, and Agent surfaces:
/// - Translucent glass navigation sidebar (`tokens.rail_bg`) with spring-gliding selection pill
/// - Quiet editorial header with native ghost Close button and live theme indicator
/// - Grouped translucent glass sections with clean hierarchy and zero nested card-in-card clutter
pub fn render_settings_pane(
    shell: &ShellView,
    pane_id: PaneId,
    full_page: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let settings = cx.global::<AppThemeState>().settings.clone();
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let active_pack = theme_pack_by_id(&settings.theme_id);

    // Sliding sidebar active pill offset (33px row + 3px gap = 36px pitch).
    let active_idx = shell.settings_category.index() as f32;
    let nav_y = spring_f32(
        "settings-nav-pill-y",
        active_idx * 36.0,
        nav_spring(),
        window,
        cx,
    );

    // True 0 -> 1 eased crossfade + subtle vertical settle on every category switch.
    let page_key = SharedString::from(format!("settings-page-{}", shell.settings_category.index()));
    let page_fade = sample_enter(page_key, 165, window, cx).clamp(0.0, 1.0);

    let query = shell.settings_search_query.trim().to_lowercase();
    let is_searching = !query.is_empty();
    let active_cat = shell.settings_category;

    let hover_bg = tokens.hover_bg;
    let active_bg = mix_hsla(tokens.active_bg, tokens.accent, if is_dark { 0.12 } else { 0.08 });
    let border_subtle = tokens.border_subtle;
    let accent = tokens.accent;

    let nav_group = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .when(!is_searching, |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(nav_y))
                    .left_0()
                    .right_0()
                    .h(px(33.0))
                    .rounded(px(9.0))
                    .bg(active_bg)
                    .border_1()
                    .border_color(mix_hsla(border_subtle, accent, 0.25)),
            )
        })
        .children(SettingsCategory::ALL.iter().copied().map(|cat| {
            let selected = !is_searching && active_cat == cat;
            div()
                .id(SharedString::from(format!("settings-nav-{}", cat.index())))
                .relative()
                .h(px(33.0))
                .px(px(9.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_settings_category(cat, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            div()
                                .w(px(21.0))
                                .h(px(21.0))
                                .rounded(px(6.0))
                                .bg(if selected {
                                    accent.opacity(if is_dark { 0.18 } else { 0.14 })
                                } else {
                                    Hsla::transparent_black()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(cat.icon())
                                        .size(px(13.0))
                                        .text_color(if selected { accent } else { tokens.text_muted }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                })
                                .child(cat.label()),
                        ),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint.opacity(if selected { 0.85 } else { 0.45 }))
                        .child(cat.shortcut_hint()),
                )
        }));

    let nav_rail_bg = if tokens.pane_bg.a >= 0.99 {
        mix_hsla(
            tokens.pane_bg,
            if is_dark { Hsla::black() } else { Hsla::black() },
            if is_dark { 0.14 } else { 0.03 },
        )
    } else {
        tokens.rail_bg
    };

    let in_float = settings.layout == LayoutMode::Float;
    let in_right_rail =
        settings.layout == LayoutMode::Rail && settings.rail_side == RailSide::Right;
    let sidebar = div()
        .w(px(232.0))
        .h_full()
        .flex_none()
        .bg(nav_rail_bg)
        .border_r_1()
        .border_color(border_subtle)
        .px(px(12.0))
        .pt(px(if in_float {
            54.0
        } else if in_right_rail {
            38.0
        } else {
            16.0
        }))
        .pb(px(12.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(5.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child("Settings"),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint)
                        .child("⌘,"),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .rounded(px(8.0))
                .bg(settings_recessed_bg(&tokens))
                .border_1()
                .border_color(border_subtle)
                .whitespace_nowrap()
                .child(
                    Input::new(&shell.settings_controls.search_input)
                        .small()
                        .appearance(false)
                        .cleanable(true)
                        .prefix(
                            Icon::new(IconName::Search)
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                        ),
                ),
        )
        .child(nav_group)
        .child(div().flex_1())
        // Live active theme & material status card
        .child(
            div()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(settings_recessed_bg(&tokens))
                .border_1()
                .border_color(border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(active_pack.name),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(format!(
                                    "{} · {}",
                                    settings.layout.label(),
                                    settings.window_material.label()
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(tokens.accent))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(tokens.ansi_palette[4]),
                        )
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(tokens.ansi_palette[5]),
                        ),
                ),
        )
        .child(
            div()
                .pt(px(8.0))
                .border_t_1()
                .border_color(border_subtle)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .id("settings-open-json-btn")
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_json_in_viewer(window, cx);
                        }))
                        .child(
                            Icon::new(IconName::Braces)
                                .size(px(12.5))
                                .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .text_size(px(11.8))
                                .text_color(tokens.text_muted)
                                .child("Open settings.json"),
                        ),
                )
                .child(
                    div()
                        .id("settings-reset-btn")
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_settings_to_default(window, cx);
                        }))
                        .child(
                            Icon::new(IconName::RotateCcw)
                                .size(px(12.5))
                                .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .text_size(px(11.8))
                                .text_color(tokens.text_muted)
                                .child("Reset defaults"),
                        ),
                ),
        );

    let header = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        // Whisper-thin theme gradient hairline anchoring Settings to TermEmu's active theme
        .child(render_animated_theme_gradient_line(
            0.0,
            &tokens,
            1.5,
            0.55,
            true,
        ))
        .child(
            div()
                .h(px(if in_float { 104.0 } else { 64.0 }))
                .pt(px(if in_float { 46.0 } else { 4.0 }))
                .px(px(28.0))
                .border_b_1()
                .border_color(border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(16.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(if is_searching {
                                    format!("Search: {}", shell.settings_search_query.trim())
                                } else {
                                    active_cat.label().to_string()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(if is_searching {
                                    "Filtered settings matching your query.".to_string()
                                } else {
                                    active_cat.subtitle().to_string()
                                }),
                        ),
                )
                .child(
                    Button::new("settings-close-btn")
                        .icon(IconName::X)
                        .ghost()
                        .small()
                        .accessibility_label("Close Settings")
                        .tooltip("Close Settings (Esc)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.recording_shortcut_id = None;
                            this.close_pane_by_id(pane_id, window, cx);
                        })),
                ),
        );

    let compact_split = !full_page;
    let compact_nav_bar = compact_split.then(|| {
        div()
            .w_full()
            .px(px(18.0))
            .py(px(8.0))
            .flex_none()
            .bg(nav_rail_bg)
            .border_b_1()
            .border_color(border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .overflow_x_hidden()
                    .children(SettingsCategory::ALL.iter().copied().map(|cat| {
                        let selected = !is_searching && active_cat == cat;
                        div()
                            .id(SharedString::from(format!("settings-top-nav-{}", cat.index())))
                            .h(px(27.0))
                            .px(px(9.0))
                            .rounded(px(7.0))
                            .when(selected, |d| {
                                d.bg(active_bg)
                                    .border_1()
                                    .border_color(mix_hsla(border_subtle, accent, 0.30))
                            })
                            .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_settings_category(cat, window, cx);
                            }))
                            .child(
                                Icon::new(cat.icon())
                                    .size(px(12.0))
                                    .text_color(if selected { accent } else { tokens.text_muted }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if selected {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .child(cat.label()),
                            )
                    })),
            )
            .child(
                div()
                    .w(px(184.0))
                    .flex_none()
                    .rounded(px(7.0))
                    .bg(settings_recessed_bg(&tokens))
                    .border_1()
                    .border_color(border_subtle)
                    .whitespace_nowrap()
                    .child(
                        Input::new(&shell.settings_controls.search_input)
                            .small()
                            .appearance(false)
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(px(12.0))
                                    .text_color(tokens.text_faint),
                            ),
                    ),
            )
            .into_any_element()
    });

    let page_body: AnyElement = if is_searching {
        render_search_results_page(&query, shell, &settings, &tokens, cx)
    } else {
        match active_cat {
            SettingsCategory::Appearance => {
                render_appearance_page(shell, &settings, &tokens, cx)
            }
            SettingsCategory::Terminal => render_terminal_page(shell, &settings, &tokens, cx),
            SettingsCategory::Agent => render_agent_page(shell, &settings, &tokens, window, cx),
            SettingsCategory::FilesAndViewer => render_files_page(shell, &settings, &tokens, cx),
            SettingsCategory::Notifications => {
                render_notifications_page(shell, &settings, &tokens, cx)
            }
            SettingsCategory::Keyboard => render_keyboard_page(shell, &settings, &tokens, cx),
            SettingsCategory::Sessions => render_sessions_page(shell, &settings, &tokens, cx),
        }
    };

    let content_scroll = div()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id("settings-content-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&shell.settings_controls.content_scroll)
                .px(px(if compact_split { 18.0 } else { 30.0 }))
                .py(px(if compact_split { 16.0 } else { 24.0 }))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .relative()
                                .top(px((1.0 - page_fade) * 5.0))
                                .opacity(page_fade.clamp(0.0, 1.0))
                                .w_full()
                                .max_w(px(780.0))
                                .pb(px(40.0))
                                .child(page_body),
                        ),
                ),
        )
        .vertical_scrollbar(&shell.settings_controls.content_scroll);

    let main_col = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(compact_nav_bar, |d, bar| d.child(bar))
        .child(content_scroll);

    div()
        .id("settings-pane-root")
        .size_full()
        .bg(tokens.pane_bg)
        .overflow_hidden()
        .flex()
        .flex_row()
        .when(!compact_split, |d| d.child(sidebar))
        .child(main_col)
        .into_any_element()
}

fn section_block(
    title: &'static str,
    subtitle: Option<&'static str>,
    tokens: &crate::theme::ThemeTokens,
    body: AnyElement,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .px(px(4.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child(title),
                )
                .when_some(subtitle, |el, sub| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(sub),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .rounded(px(12.0))
                .bg(settings_glass_card_bg(tokens))
                .border_1()
                .border_color(tokens.border_subtle)
                .px(px(16.0))
                .py(px(14.0))
                .child(body),
        )
        .into_any_element()
}

fn slider_tile(
    label: &'static str,
    value_label: String,
    slider: &Entity<SliderState>,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .px(px(11.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .bg(settings_recessed_bg(tokens))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(label),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .child(value_label),
                ),
        )
        .child(div().w_full().child(Slider::new(slider)))
        .into_any_element()
}

fn slider_grid(
    items: Vec<(&'static str, String, &Entity<SliderState>)>,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let rows: Vec<AnyElement> = items
        .chunks(2)
        .map(|pair| {
            div()
                .w_full()
                .flex()
                .gap(px(10.0))
                .children(
                    pair.iter()
                        .map(|(lbl, val, s)| slider_tile(lbl, val.clone(), s, tokens)),
                )
                .when(pair.len() == 1, |d| d.child(div().flex_1().min_w_0()))
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(rows)
        .into_any_element()
}

fn setting_row(
    label: &'static str,
    description: Option<&'static str>,
    tokens: &crate::theme::ThemeTokens,
    control: AnyElement,
) -> AnyElement {
    div()
        .w_full()
        .min_h(px(38.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(label),
                )
                .when_some(description, |el, desc| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(desc),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn slider_row(
    label: &'static str,
    value_label: String,
    slider: &Entity<SliderState>,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    div()
        .w_full()
        .min_h(px(34.0))
        .py(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .w(px(150.0))
                .flex_none()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child(label),
        )
        .child(div().flex_1().min_w(px(120.0)).child(Slider::new(slider)))
        .child(
            div()
                .w(px(48.0))
                .flex_none()
                .text_right()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(11.0))
                .text_color(tokens.text_muted)
                .child(value_label),
        )
        .into_any_element()
}

fn setting_slider_row(
    label: &'static str,
    description: Option<&'static str>,
    value_label: String,
    slider: &Entity<SliderState>,
    dimmed: bool,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    div()
        .w_full()
        .min_h(px(38.0))
        .py(px(6.0))
        .when(dimmed, |d| d.opacity(0.45))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(label),
                )
                .when_some(description, |el, desc| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(desc),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .w(px(236.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().flex_1().min_w(px(130.0)).child(Slider::new(slider)))
                .child(
                    div()
                        .min_w(px(50.0))
                        .px(px(7.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .bg(settings_recessed_bg(tokens))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(value_label),
                ),
        )
        .into_any_element()
}

fn format_tokens_short(tokens: u32) -> String {
    if tokens >= 1_000 {
        let k = tokens as f32 / 1_024.0;
        if (k - k.round()).abs() < 0.05 {
            format!("{}k", k.round() as u32)
        } else {
            format!("{k:.1}k")
        }
    } else {
        format!("{tokens}")
    }
}

fn format_delay_ms(ms: u32) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms % 1_000 == 0 {
        format!("{}s", ms / 1_000)
    } else {
        format!("{:.1}s", ms as f32 / 1_000.0)
    }
}

fn segmented_control<const N: usize>(
    id_prefix: &'static str,
    options: [(&'static str, bool); N],
    on_pick: impl Fn(&mut ShellView, usize, &mut Context<ShellView>) + Copy + 'static,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let active_bg = mix_hsla(
        tokens.active_bg,
        tokens.accent,
        if tokens.is_dark { 0.14 } else { 0.08 },
    );
    let hover_bg = tokens.hover_bg;
    let text_color = tokens.text;
    let muted = tokens.text_muted;
    let border_subtle = tokens.border_subtle;

    div()
        .p(px(2.5))
        .rounded(px(8.0))
        .bg(settings_recessed_bg(tokens))
        .border_1()
        .border_color(border_subtle)
        .flex()
        .items_center()
        .gap(px(2.0))
        .children(options.into_iter().enumerate().map(|(idx, (label, active))| {
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(5.5))
                .when(active, |d| {
                    d.bg(active_bg)
                        .border_1()
                        .border_color(mix_hsla(border_subtle, tokens.accent, 0.24))
                })
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { text_color } else { muted })
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_pick(this, idx, cx);
                }))
                .child(label)
        }))
        .into_any_element()
}

fn render_live_preview_card(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let pack = theme_pack_by_id(&settings.theme_id);
    let bg = tokens.term_bg.opacity(settings.pane_opacity.clamp(0.45, 1.0));
    let prompt_green = tokens.ansi_palette[2];
    let dir_blue = tokens.ansi_palette[4];
    let kw_mag = tokens.ansi_palette[5];
    let str_gold = tokens.ansi_palette[3];

    let preview_rad = settings.pane_radius.clamp(2.0, 14.0);
    div()
        .w_full()
        .rounded(px(preview_rad))
        .bg(bg)
        .border_1()
        .border_color(tokens.border_strong)
        .child(
            div()
                .h(px(26.0))
                .px(px(12.0))
                .rounded_t(px((preview_rad - 1.0).max(1.0)))
                .border_b_1()
                .border_color(tokens.border_subtle)
                .bg(tokens.pane_header_bg)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(format!(
                            "{}  ·  {}",
                            pack.name,
                            settings.layout.label()
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .children([1, 2, 3, 4, 5, 6].into_iter().map(|i| {
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .bg(tokens.ansi_palette[i])
                        })),
                ),
        )
        .child(
            div()
                .p(px(settings.pane_padding.clamp(8.0, 18.0)))
                .font_family(tokens.font_family.clone())
                .text_size(px((settings.font_size - 0.5).clamp(11.0, 14.5)))
                .line_height(px(19.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_color(prompt_green).child("➜"))
                        .child(div().text_color(dir_blue).child("term-emu"))
                        .child(div().text_color(tokens.term_fg).child("cargo run --release")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_color(kw_mag).child("Finished"))
                        .child(div().text_color(str_gold).child("`release`"))
                        .child(
                            div()
                                .text_color(tokens.text_muted)
                                .child("target(s) · 120 Hz Metal"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_color(prompt_green).child("➜"))
                        .child(div().text_color(dir_blue).child("term-emu"))
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(14.0))
                                .rounded(px(1.5))
                                .bg(tokens.cursor_color),
                        ),
                ),
        )
        .into_any_element()
}

fn render_layout_mini_preview(
    layout: LayoutMode,
    rail_side: RailSide,
    preview_bg: gpui_kit::Hsla,
    chrome: gpui_kit::Hsla,
    accent: gpui_kit::Hsla,
    border_color: gpui_kit::Hsla,
    w: f32,
    h: f32,
) -> AnyElement {
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(6.0))
        .bg(preview_bg)
        .border_1()
        .border_color(border_color)
        .overflow_hidden()
        .p(px(4.0))
        .child(match layout {
            LayoutMode::Rail if rail_side == RailSide::Right => div()
                .size_full()
                .flex()
                .gap(px(3.0))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.5)))
                .child(div().w(px(14.0)).h_full().rounded(px(2.0)).bg(chrome)),
            LayoutMode::Rail => div()
                .size_full()
                .flex()
                .gap(px(3.0))
                .child(div().w(px(14.0)).h_full().rounded(px(2.0)).bg(chrome))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.5))),
            LayoutMode::Float => div()
                .size_full()
                .relative()
                .rounded(px(2.5))
                .bg(chrome.opacity(0.45))
                .child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(div().w(px(32.0)).h(px(5.5)).rounded_full().bg(accent.opacity(0.80))),
                ),
            LayoutMode::Studio => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(div().w_full().h(px(6.0)).rounded(px(1.5)).bg(chrome))
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .flex()
                        .gap(px(3.0))
                        .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.5)))
                        .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.35))),
                ),
            LayoutMode::Dock => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .gap(px(3.0))
                .child(div().w_full().flex_1().rounded(px(2.0)).bg(chrome.opacity(0.45)))
                .child(div().w_full().h(px(7.0)).rounded(px(2.0)).bg(accent.opacity(0.65))),
            LayoutMode::Focus => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(div().w_full().flex_1().rounded(px(2.0)).bg(chrome.opacity(0.42)))
                .child(
                    div()
                        .w_full()
                        .h(px(4.5))
                        .rounded(px(1.0))
                        .bg(chrome)
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .px(px(2.0))
                        .child(div().w(px(10.0)).h(px(2.0)).rounded_full().bg(accent.opacity(0.85)))
                        .child(div().w(px(8.0)).h(px(2.0)).rounded_full().bg(chrome)),
                ),
        })
        .into_any_element()
}

fn render_traffic_dots(size: f32) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(size * 0.55))
        .child(div().w(px(size)).h(px(size)).rounded_full().bg(rgb_hex(0xFF5F56)))
        .child(div().w(px(size)).h(px(size)).rounded_full().bg(rgb_hex(0xFFBD2E)))
        .child(div().w(px(size)).h(px(size)).rounded_full().bg(rgb_hex(0x27C93F)))
        .into_any_element()
}

fn render_mini_term_lines(
    pack: &'static ThemePack,
    mono: &SharedString,
    compact: bool,
) -> AnyElement {
    let fg = rgb_hex(pack.term_fg);
    let muted = mix_hsla(fg, rgb_hex(pack.term_bg), 0.45);
    let green = rgb_hex(pack.ansi[2]);
    let blue = rgb_hex(pack.ansi[4]);
    let mag = rgb_hex(pack.ansi[5]);
    let yellow = rgb_hex(pack.ansi[3]);
    let cursor = rgb_hex(pack.cursor_rgb);
    let sz = if compact { 7.5 } else { 8.5 };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(if compact { 1.5 } else { 2.5 }))
        .font_family(mono.clone())
        .text_size(px(sz))
        .line_height(px(sz + 3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.5))
                .overflow_hidden()
                .child(div().text_color(green).child("➜"))
                .child(div().text_color(blue).child("~/app"))
                .child(div().text_color(mag).child("main"))
                .child(div().text_color(fg).truncate().child("cargo check")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.5))
                .overflow_hidden()
                .child(div().text_color(green).child("✓"))
                .child(div().text_color(yellow).child("Finished"))
                .child(div().text_color(muted).truncate().child("0.4s · 0 warnings")),
        )
        .when(!compact, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .child(div().text_color(green).child("➜"))
                    .child(div().text_color(blue).child("~/app"))
                    .child(
                        div()
                            .w(px(4.5))
                            .h(px(8.5))
                            .rounded(px(1.0))
                            .bg(cursor),
                    ),
            )
        })
        .into_any_element()
}

fn render_design_preset_mockup(
    schema: &'static DesignSchema,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let pack = theme_pack_by_id(schema.theme_id);
    let is_dark = matches!(schema.appearance, AppearanceMode::Dark);
    let term_bg = rgb_hex(pack.term_bg);
    let fg = rgb_hex(pack.term_fg);
    let accent = rgb_hex(pack.accent_rgb());
    let blue = rgb_hex(pack.ansi[4]);
    let chrome_bg = if is_dark {
        mix_hsla(term_bg, Hsla::white(), 0.065)
    } else {
        mix_hsla(term_bg, Hsla::black(), 0.055)
    };
    let surface_rim = if is_dark {
        Hsla::white().opacity(0.12)
    } else {
        Hsla::black().opacity(0.11)
    };
    let subtle_line = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
    let muted_fg = mix_hsla(fg, term_bg, 0.45);
    let pill_bg = if is_dark {
        mix_hsla(term_bg, Hsla::white(), 0.11)
    } else {
        mix_hsla(term_bg, Hsla::white(), 0.65)
    };
    let win_radius = (schema.pane_radius * 0.55).clamp(2.0, 8.0);
    let win_alpha = match schema.material {
        WindowMaterial::Solid => 1.0,
        WindowMaterial::Clear => 0.92,
        WindowMaterial::LiquidGlass => 0.84,
    };

    // Subtle wallpaper backdrop behind the miniature window so Liquid Glass / Clear
    // visually contrast against Solid presets.
    let wall_base = if is_dark {
        mix_hsla(term_bg, accent, 0.18)
    } else {
        mix_hsla(term_bg, accent, 0.14)
    };

    let window_body: AnyElement = match schema.layout {
        LayoutMode::Rail if schema.rail_side == RailSide::Right => div()
            .size_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(term_bg.opacity(win_alpha))
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(render_traffic_dots(4.5))
                    .child(render_mini_term_lines(pack, &tokens.ui_mono, true)),
            )
            .child(
                div()
                    .w(px(64.0))
                    .h_full()
                    .flex_none()
                    .bg(chrome_bg.opacity(win_alpha))
                    .border_l_1()
                    .border_color(subtle_line)
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(2.5))
                            .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55)))
                            .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55)))
                            .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55))),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(14.0))
                            .px(px(4.5))
                            .rounded(px(3.5))
                            .bg(accent.opacity(0.22))
                            .border_1()
                            .border_color(accent.opacity(0.45))
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().w(px(3.5)).h(px(3.5)).rounded_full().bg(accent))
                            .child(
                                div()
                                    .text_size(px(7.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child("term-emu"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(12.0))
                            .px(px(4.5))
                            .flex()
                            .items_center()
                            .text_size(px(7.0))
                            .text_color(muted_fg)
                            .child("build"),
                    ),
            )
            .into_any_element(),

        LayoutMode::Rail => div()
            .size_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .w(px(64.0))
                    .h_full()
                    .flex_none()
                    .bg(chrome_bg.opacity(win_alpha))
                    .border_r_1()
                    .border_color(subtle_line)
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(render_traffic_dots(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.5))
                                    .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55)))
                                    .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55)))
                                    .child(div().w(px(4.0)).h(px(4.0)).rounded(px(1.0)).bg(muted_fg.opacity(0.55))),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(14.0))
                            .px(px(4.5))
                            .rounded(px(3.5))
                            .bg(accent.opacity(0.22))
                            .border_1()
                            .border_color(accent.opacity(0.45))
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().w(px(3.5)).h(px(3.5)).rounded_full().bg(accent))
                            .child(
                                div()
                                    .text_size(px(7.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child("term-emu"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(12.0))
                            .px(px(4.5))
                            .flex()
                            .items_center()
                            .text_size(px(7.0))
                            .text_color(muted_fg)
                            .child("api-server"),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(12.0))
                            .px(px(4.5))
                            .flex()
                            .items_center()
                            .text_size(px(7.0))
                            .text_color(muted_fg.opacity(0.75))
                            .child("claude"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(term_bg.opacity(win_alpha))
                    .p(px(8.0))
                    .child(render_mini_term_lines(pack, &tokens.ui_mono, false)),
            )
            .into_any_element(),

        LayoutMode::Float => div()
            .relative()
            .size_full()
            .bg(term_bg.opacity(win_alpha))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(px(22.0))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(render_traffic_dots(4.5))
                    .child(
                        div()
                            .h(px(15.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(pill_bg)
                            .border_1()
                            .border_color(accent.opacity(0.45))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().w(px(4.0)).h(px(4.0)).rounded_full().bg(accent))
                            .child(
                                div()
                                    .text_size(px(7.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child("term-emu"),
                            )
                            .child(div().text_size(px(7.0)).text_color(muted_fg).child("api")),
                    )
                    .child(div().w(px(18.0))),
            )
            .child(
                div()
                    .flex_1()
                    .px(px(9.0))
                    .py(px(5.0))
                    .child(render_mini_term_lines(pack, &tokens.ui_mono, false)),
            )
            .into_any_element(),

        LayoutMode::Studio => div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(18.0))
                    .w_full()
                    .px(px(6.0))
                    .bg(chrome_bg.opacity(win_alpha))
                    .border_b_1()
                    .border_color(subtle_line)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(render_traffic_dots(4.5))
                    .child(
                        div()
                            .h(px(12.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .bg(term_bg)
                            .border_1()
                            .border_color(subtle_line)
                            .flex()
                            .items_center()
                            .text_size(px(7.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child("term-emu"),
                    )
                    .child(
                        div()
                            .text_size(px(7.0))
                            .text_color(muted_fg)
                            .child("server"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .bg(term_bg.opacity(win_alpha))
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p(px(7.0))
                            .border_r_1()
                            .border_color(subtle_line)
                            .child(render_mini_term_lines(pack, &tokens.ui_mono, true)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p(px(7.0))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(7.5))
                            .line_height(px(10.5))
                            .flex()
                            .flex_col()
                            .gap(px(1.5))
                            .child(div().text_color(blue).child("fn main() {"))
                            .child(div().text_color(muted_fg).child("  run_app();"))
                            .child(div().text_color(blue).child("}")),
                    ),
            )
            .into_any_element(),

        LayoutMode::Dock => div()
            .size_full()
            .bg(term_bg.opacity(win_alpha))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(14.0))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .child(render_traffic_dots(4.5)),
            )
            .child(
                div()
                    .flex_1()
                    .px(px(9.0))
                    .py(px(2.0))
                    .child(render_mini_term_lines(pack, &tokens.ui_mono, true)),
            )
            .child(
                div()
                    .h(px(20.0))
                    .w_full()
                    .px(px(7.0))
                    .bg(chrome_bg.opacity(0.95))
                    .border_t_1()
                    .border_color(subtle_line)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().w(px(12.0)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .h(px(13.0))
                                    .px(px(6.0))
                                    .rounded(px(3.5))
                                    .bg(accent.opacity(0.24))
                                    .border_b_1()
                                    .border_color(accent)
                                    .flex()
                                    .items_center()
                                    .text_size(px(7.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child("term-emu"),
                            )
                            .child(
                                div()
                                    .h(px(13.0))
                                    .px(px(5.0))
                                    .rounded(px(3.5))
                                    .flex()
                                    .items_center()
                                    .text_size(px(7.0))
                                    .text_color(muted_fg)
                                    .child("logs"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(muted_fg.opacity(0.5)))
                            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent)),
                    ),
            )
            .into_any_element(),

        LayoutMode::Focus => div()
            .size_full()
            .bg(term_bg.opacity(win_alpha))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .p(px(9.0))
                    .child(render_mini_term_lines(pack, &tokens.ui_mono, false)),
            )
            .child(
                div()
                    .h(px(15.0))
                    .w_full()
                    .px(px(6.0))
                    .bg(chrome_bg)
                    .border_t_1()
                    .border_color(subtle_line)
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(7.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().text_color(accent).font_weight(FontWeight::SEMIBOLD).child("[0:app]"))
                            .child(div().text_color(muted_fg).child("1:api"))
                            .child(div().text_color(muted_fg).child("2:web")),
                    )
                    .child(div().text_color(muted_fg).child("12:42")),
            )
            .into_any_element(),
    };

    div()
        .w_full()
        .h(px(116.0))
        .rounded(px(8.0))
        .bg(wall_base)
        .p(px(6.0))
        .border_1()
        .border_color(tokens.border_subtle)
        .overflow_hidden()
        .child(
            div()
                .size_full()
                .rounded(px(win_radius))
                .border_1()
                .border_color(surface_rim)
                .overflow_hidden()
                .child(window_body),
        )
        .into_any_element()
}

fn render_design_preset_card(
    schema: &'static DesignSchema,
    active: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let pack = theme_pack_by_id(schema.theme_id);
    let hover_bg = tokens.hover_bg;

    div()
        .id(SharedString::from(format!("preset-card-{}", schema.id)))
        .flex_1()
        .min_w_0()
        .p(px(9.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(if active {
            tokens.accent.opacity(0.80)
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            mix_hsla(tokens.active_bg, tokens.accent, if tokens.is_dark { 0.14 } else { 0.08 })
        } else {
            settings_recessed_bg(tokens)
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_design_schema(schema.id, window, cx);
        }))
        .child(render_design_preset_mockup(schema, tokens))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .truncate()
                                .child(schema.name),
                        )
                        .when(active, |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .h(px(17.0))
                                    .rounded_full()
                                    .bg(tokens.accent.opacity(0.18))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child("Active"),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .truncate()
                        .child(format!(
                            "{} · {} · {}",
                            schema.layout.label(),
                            schema.material.label(),
                            pack.name
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .truncate()
                        .child(schema.tagline),
                ),
        )
        .into_any_element()
}

fn render_theme_swatch_card(
    pack: &'static ThemePack,
    active: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let is_dark = matches!(pack.appearance, AppearanceMode::Dark);
    let bg = rgb_hex(pack.term_bg);
    let fg = rgb_hex(pack.term_fg);
    let accent = rgb_hex(pack.accent_rgb());
    let header_bg = if is_dark {
        mix_hsla(bg, Hsla::white(), 0.06)
    } else {
        mix_hsla(bg, Hsla::black(), 0.05)
    };
    let line_col = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };

    div()
        .id(SharedString::from(format!("theme-card-{}", pack.id)))
        .flex_1()
        .min_w_0()
        .p(px(9.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(if active {
            tokens.accent.opacity(0.80)
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            mix_hsla(tokens.active_bg, tokens.accent, if tokens.is_dark { 0.14 } else { 0.08 })
        } else {
            settings_recessed_bg(tokens)
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.apply_theme_pack(pack.id, cx);
        }))
        .child(
            div()
                .w_full()
                .rounded(px(7.0))
                .bg(bg)
                .border_1()
                .border_color(line_col)
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(20.0))
                        .px(px(8.0))
                        .rounded_t(px(6.0))
                        .bg(header_bg)
                        .border_b_1()
                        .border_color(line_col)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(render_traffic_dots(5.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.5))
                                .children([1, 2, 3, 4, 5, 6].into_iter().map(|idx| {
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .rounded_full()
                                        .bg(rgb_hex(pack.ansi[idx]))
                                })),
                        ),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(7.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(9.5))
                        .line_height(px(13.5))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .overflow_hidden()
                                .child(div().text_color(rgb_hex(pack.ansi[2])).child("➜"))
                                .child(div().text_color(rgb_hex(pack.ansi[4])).child("~/app"))
                                .child(div().text_color(rgb_hex(pack.ansi[5])).child("git:(main)"))
                                .child(div().text_color(fg).truncate().child("status")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .overflow_hidden()
                                .child(div().text_color(rgb_hex(pack.ansi[3])).child("M"))
                                .child(div().text_color(fg).child("theme.rs"))
                                .child(div().text_color(rgb_hex(pack.ansi[2])).child("+42"))
                                .child(div().text_color(rgb_hex(pack.ansi[1])).child("-8"))
                                .child(
                                    div()
                                        .w(px(5.0))
                                        .h(px(10.0))
                                        .rounded(px(1.0))
                                        .bg(rgb_hex(pack.cursor_rgb)),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .px(px(2.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().flex_none().bg(accent))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .truncate()
                                        .child(pack.name),
                                ),
                        )
                        .when(active, |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .bg(tokens.accent.opacity(0.18))
                                    .flex()
                                    .items_center()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child("Active"),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .truncate()
                        .child(pack.subtitle),
                ),
        )
        .into_any_element()
}

fn render_appearance_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let filter = shell.settings_theme_filter;
    let filtered_packs: Vec<&'static ThemePack> = THEME_PACKS
        .iter()
        .filter(|p| filter.matches(p.category))
        .collect();

    let preset_rows: Vec<AnyElement> = DESIGN_SCHEMAS
        .chunks(2)
        .map(|pair| {
            div()
                .w_full()
                .flex()
                .gap(px(10.0))
                .children(pair.iter().map(|s| {
                    render_design_preset_card(s, settings.design_schema_id == s.id, tokens, cx)
                }))
                .when(pair.len() == 1, |d| d.child(div().flex_1().min_w_0()))
                .into_any_element()
        })
        .collect();

    let theme_rows: Vec<AnyElement> = filtered_packs
        .chunks(2)
        .map(|pair| {
            div()
                .w_full()
                .flex()
                .gap(px(10.0))
                .children(pair.iter().map(|p| {
                    render_theme_swatch_card(p, settings.theme_id == p.id, tokens, cx)
                }))
                .when(pair.len() == 1, |d| d.child(div().flex_1().min_w_0()))
                .into_any_element()
        })
        .collect();

    let filter_bar = div()
        .flex()
        .flex_wrap()
        .gap(px(4.0))
        .children(ThemeFilter::ALL_FILTERS.iter().copied().map(|f| {
            let active = f == filter;
            let hover_bg = tokens.hover_bg;
            div()
                .id(SharedString::from(format!("theme-filter-{}", f.label())))
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .when(active, |d| d.bg(tokens.active_bg))
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_theme_filter = f;
                    cx.notify();
                }))
                .child(f.label())
        }));

    let active_pack = theme_pack_by_id(&settings.theme_id);
    let accent_strip = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .children(AccentPreset::ALL.iter().copied().map(|preset| {
            let selected = settings.accent_preset == preset;
            let dot = rgb_hex(preset.swatch_rgb().unwrap_or_else(|| active_pack.accent_rgb()));
            let hover_bg = tokens.hover_bg;
            div()
                .id(SharedString::from(format!("accent-pill-{}", preset.label())))
                .h(px(25.0))
                .px(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    tokens.accent.opacity(0.80)
                } else {
                    tokens.border_subtle
                })
                .when(selected, |d| d.bg(tokens.active_bg))
                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.accent_preset = preset, cx);
                }))
                .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(dot))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected {
                            tokens.text
                        } else {
                            tokens.text_muted
                        })
                        .child(preset.label()),
                )
        }));

    let c = &shell.settings_controls;
    let adj = settings.color_adjustments;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .child(render_live_preview_card(settings, tokens))
        .child(section_block(
            "Workspace layout",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child({
                    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
                    let chrome = if is_dark {
                        gpui_kit::Hsla::white().opacity(0.16)
                    } else {
                        gpui_kit::Hsla::black().opacity(0.14)
                    };
                    let preview_bg = tokens.term_bg;
                    let hover_bg = tokens.hover_bg;
                    let active_bg = tokens.active_bg;
                    let accent = tokens.accent;
                    let rail_side = settings.rail_side;
                    div()
                        .w_full()
                        .flex()
                        .items_stretch()
                        .gap(px(8.0))
                        .children(LayoutMode::ALL.iter().copied().map(|mode| {
                            let selected = settings.layout == mode;
                            div()
                                .id(SharedString::from(format!("layout-card-{}", mode.label())))
                                .flex_1()
                                .min_w_0()
                                .p(px(8.0))
                                .rounded(px(9.0))
                                .border_1()
                                .border_color(if selected {
                                    accent.opacity(0.75)
                                } else {
                                    tokens.border_subtle
                                })
                                .bg(if selected {
                                    active_bg
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(6.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_layout_mode(mode, cx);
                                }))
                                .child(render_layout_mini_preview(
                                    mode,
                                    rail_side,
                                    preview_bg,
                                    chrome,
                                    accent,
                                    if selected {
                                        accent.opacity(0.55)
                                    } else {
                                        tokens.border_strong
                                    },
                                    72.0,
                                    44.0,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if selected {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .child(mode.label()),
                                )
                        }))
                })
                .when(settings.layout == LayoutMode::Rail, |el| {
                    el.child(setting_row(
                        "Rail position",
                        None,
                        tokens,
                        segmented_control(
                            "set-rail-side",
                            [
                                ("Left", settings.rail_side == RailSide::Left),
                                ("Right", settings.rail_side == RailSide::Right),
                            ],
                            |this, idx, cx| {
                                let side = if idx == 0 {
                                    RailSide::Left
                                } else {
                                    RailSide::Right
                                };
                                this.set_rail_side(side, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                })
                .child(setting_row(
                    "Material",
                    None,
                    tokens,
                    segmented_control(
                        "set-material",
                        [
                            ("Glass", settings.window_material == WindowMaterial::LiquidGlass),
                            ("Clear", settings.window_material == WindowMaterial::Clear),
                            ("Solid", settings.window_material == WindowMaterial::Solid),
                        ],
                        |this, idx, cx| {
                            let mat = match idx {
                                0 => WindowMaterial::LiquidGlass,
                                1 => WindowMaterial::Clear,
                                _ => WindowMaterial::Solid,
                            };
                            this.mutate_settings(|s| s.window_material = mat, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Mode",
                    Some("Auto-pairs a matching Dark or Light color scheme when switching."),
                    tokens,
                    segmented_control(
                        "set-mode",
                        [
                            ("Dark", settings.appearance_mode == AppearanceMode::Dark),
                            ("Light", settings.appearance_mode == AppearanceMode::Light),
                        ],
                        |this, idx, cx| {
                            let m = if idx == 0 {
                                AppearanceMode::Dark
                            } else {
                                AppearanceMode::Light
                            };
                            this.set_appearance_mode(m, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Density",
                    None,
                    tokens,
                    segmented_control(
                        "set-density",
                        [
                            ("Compact", settings.ui_density == UiDensity::Compact),
                            ("Default", settings.ui_density == UiDensity::Comfortable),
                            ("Spacious", settings.ui_density == UiDensity::Spacious),
                        ],
                        |this, idx, cx| {
                            let d = match idx {
                                0 => UiDensity::Compact,
                                1 => UiDensity::Comfortable,
                                _ => UiDensity::Spacious,
                            };
                            this.mutate_settings(|s| s.ui_density = d, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Design presets",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .children(preset_rows)
                .into_any_element(),
        ))
        .child(section_block(
            "Agent layout presets",
            Some("Switch between 8 radically distinct conversation layouts, spacing rhythms, tool styles, and composer shapes."),
            tokens,
            render_agent_layout_preset_gallery(settings, tokens, cx),
        ))
        .child(section_block(
            "Color schemes",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Accent override"),
                        )
                        .child(accent_strip),
                )
                .child(setting_row(
                    "Agent backdrop gradient",
                    Some("Match the gradient behind the Agent UI to the selected color scheme."),
                    tokens,
                    segmented_control(
                        "appearance-agent-backdrop-style",
                        [
                            (
                                "Match Theme",
                                settings.agent_backdrop_style == AgentBackdropStyle::ThemeMatch,
                            ),
                            (
                                "Riot",
                                settings.agent_backdrop_style == AgentBackdropStyle::Riot,
                            ),
                            (
                                "Under Glow",
                                settings.agent_backdrop_style == AgentBackdropStyle::UnderGlow,
                            ),
                            (
                                "Glass",
                                settings.agent_backdrop_style == AgentBackdropStyle::MinimalGlass,
                            ),
                        ],
                        |this, idx, cx| {
                            let st = match idx {
                                0 => AgentBackdropStyle::ThemeMatch,
                                1 => AgentBackdropStyle::Riot,
                                2 => AgentBackdropStyle::UnderGlow,
                                _ => AgentBackdropStyle::MinimalGlass,
                            };
                            this.mutate_settings(|s| s.agent_backdrop_style = st, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(filter_bar)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .children(theme_rows),
                )
                .into_any_element(),
        ))
        .child(section_block(
            "Surface & geometry",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(slider_grid(
                    vec![
                        (
                            "Window opacity",
                            format!("{:.0}%", settings.window_opacity * 100.0),
                            &c.window_opacity,
                        ),
                        (
                            "Pane opacity",
                            format!("{:.0}%", settings.pane_opacity * 100.0),
                            &c.pane_opacity,
                        ),
                        (
                            "Unfocused opacity",
                            format!("{:.0}%", settings.unfocused_pane_opacity * 100.0),
                            &c.unfocused_opacity,
                        ),
                        (
                            "Chrome contrast",
                            format!("{:.0}%", settings.chrome_contrast * 100.0),
                            &c.chrome_contrast,
                        ),
                        (
                            "Corner radius",
                            format!("{:.0} px", settings.pane_radius),
                            &c.pane_radius,
                        ),
                        (
                            "Horizontal padding",
                            format!("{:.0} px", settings.pane_padding),
                            &c.pane_padding,
                        ),
                        (
                            "Vertical padding",
                            format!("{:.0} px", settings.pane_padding_y),
                            &c.pane_padding_y,
                        ),
                        (
                            "Pane gap",
                            format!("{:.0} px", settings.pane_margin),
                            &c.pane_margin,
                        ),
                        (
                            "Interface zoom",
                            format!("{:.0}%", settings.app_zoom * 100.0),
                            &c.app_zoom,
                        ),
                    ],
                    tokens,
                ))
                .child(
                    div()
                        .border_t_1()
                        .border_color(tokens.border_subtle)
                        .pt(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(setting_row(
                            "Rounded panes",
                            Some("Inset rounded borders around panes instead of seamless hairlines."),
                            tokens,
                            Switch::new("toggle-rounded-panes")
                                .checked(settings.rounded_panes)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    let v = *checked;
                                    this.mutate_settings(|s| s.rounded_panes = v, cx);
                                }))
                                .into_any_element(),
                        ))
                        .child(setting_row(
                            "Reduce motion",
                            Some("Disable spring and slide transitions across panels and overlays."),
                            tokens,
                            Switch::new("toggle-reduce-motion")
                                .checked(settings.reduce_motion)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    let v = *checked;
                                    this.mutate_settings(|s| s.reduce_motion = v, cx);
                                }))
                                .into_any_element(),
                        )),
                )
                .into_any_element(),
        ))
        .child(section_block(
            "Color calibration",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(slider_grid(
                    vec![
                        ("Brightness", format!("{:+.2}", adj.brightness), &c.brightness),
                        ("Contrast", format!("{:+.2}", adj.contrast), &c.contrast),
                        ("Gamma", format!("{:.2}", adj.gamma), &c.gamma),
                        ("Saturation", format!("{:+.2}", adj.saturation), &c.saturation),
                        ("Vibrance", format!("{:+.2}", adj.vibrance), &c.vibrance),
                        ("Warmth", format!("{:+.2}", adj.warmth), &c.warmth),
                    ],
                    tokens,
                ))
                .when(!adj.is_default(), |el| {
                    el.child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("reset-color-adj")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RotateCcw)
                                    .label("Reset calibration")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mutate_settings(
                                            |s| s.color_adjustments = ColorAdjustments::default(),
                                            cx,
                                        );
                                        let next = cx.global::<AppThemeState>().settings.clone();
                                        this.settings_controls.sync_from_settings(&next, window, cx);
                                    })),
                            ),
                    )
                })
                .into_any_element(),
        ))
        .into_any_element()
}

fn prompt_preview_colors(scheme: PromptColorScheme) -> (Hsla, Hsla, Hsla, Hsla, Hsla, Hsla, Hsla) {
    // Returns (dir_bg, dir_fg, git_bg, git_fg, dur_bg, meta_fg, accent)
    match scheme {
        PromptColorScheme::Tern => (
            rgb_hex(0x2563EB),
            rgb_hex(0xF8FAFC),
            rgb_hex(0x16A34A),
            rgb_hex(0x052E16),
            rgb_hex(0xD97706),
            rgb_hex(0xCBD5E1),
            rgb_hex(0x38BDF8),
        ),
        PromptColorScheme::Classic => (
            rgb_hex(0x1E293B),
            rgb_hex(0x60A5FA),
            rgb_hex(0x1F2937),
            rgb_hex(0x4ADE80),
            rgb_hex(0x1F2937),
            rgb_hex(0x94A3B8),
            rgb_hex(0x4ADE80),
        ),
        PromptColorScheme::Rainbow => (
            rgb_hex(0x0284C7),
            rgb_hex(0xFFFFFF),
            rgb_hex(0x65A30D),
            rgb_hex(0x0F172A),
            rgb_hex(0xEA580C),
            rgb_hex(0xC4B5FD),
            rgb_hex(0x22C55E),
        ),
        PromptColorScheme::Lean => (
            rgb_hex(0x1E293B),
            rgb_hex(0x38BDF8),
            rgb_hex(0x1E293B),
            rgb_hex(0x94A3B8),
            rgb_hex(0x1E293B),
            rgb_hex(0x94A3B8),
            rgb_hex(0xA855F7),
        ),
        PromptColorScheme::Pure => (
            rgb_hex(0x1E293B),
            rgb_hex(0x60A5FA),
            rgb_hex(0x1E293B),
            rgb_hex(0x9CA3AF),
            rgb_hex(0x1E293B),
            rgb_hex(0x9CA3AF),
            rgb_hex(0xEC4899),
        ),
        PromptColorScheme::Starship => (
            rgb_hex(0x164E63),
            rgb_hex(0x22D3EE),
            rgb_hex(0x3B0764),
            rgb_hex(0xC084FC),
            rgb_hex(0x422006),
            rgb_hex(0xA7F3D0),
            rgb_hex(0x4ADE80),
        ),
        PromptColorScheme::Agnoster => (
            rgb_hex(0x2563EB),
            rgb_hex(0xFFFFFF),
            rgb_hex(0x84CC16),
            rgb_hex(0x0F172A),
            rgb_hex(0xEAB308),
            rgb_hex(0xE2E8F0),
            rgb_hex(0x38BDF8),
        ),
        PromptColorScheme::Catppuccin => (
            rgb_hex(0x89B4FA),
            rgb_hex(0x1E1E2E),
            rgb_hex(0xA6E3A1),
            rgb_hex(0x1E1E2E),
            rgb_hex(0xFAB387),
            rgb_hex(0xCBA6F7),
            rgb_hex(0xF5C2E7),
        ),
        PromptColorScheme::Gruvbox => (
            rgb_hex(0x458588),
            rgb_hex(0xFBF1C7),
            rgb_hex(0x98971A),
            rgb_hex(0x282828),
            rgb_hex(0xD79921),
            rgb_hex(0xEBDBB2),
            rgb_hex(0xB8BB26),
        ),
        PromptColorScheme::Pastel => (
            rgb_hex(0x93C5FD),
            rgb_hex(0x0F172A),
            rgb_hex(0x86EFAC),
            rgb_hex(0x0F172A),
            rgb_hex(0xFDE68A),
            rgb_hex(0xE9D5FF),
            rgb_hex(0xF9A8D4),
        ),
        PromptColorScheme::TokyoNight => (
            rgb_hex(0x7AA2F7),
            rgb_hex(0x1A1B26),
            rgb_hex(0x9ECE6A),
            rgb_hex(0x1A1B26),
            rgb_hex(0xE0AF68),
            rgb_hex(0xBB9AF7),
            rgb_hex(0x7DCFFF),
        ),
        PromptColorScheme::Nord => (
            rgb_hex(0x5E81AC),
            rgb_hex(0xECEFF4),
            rgb_hex(0xA3BE8C),
            rgb_hex(0x2E3440),
            rgb_hex(0xEBCB8B),
            rgb_hex(0xD8DEE9),
            rgb_hex(0x88C0D0),
        ),
        PromptColorScheme::Dracula => (
            rgb_hex(0xBD93F9),
            rgb_hex(0x282A36),
            rgb_hex(0x50FA7B),
            rgb_hex(0x282A36),
            rgb_hex(0xFFB86C),
            rgb_hex(0x8BE9FD),
            rgb_hex(0xFF79C6),
        ),
        PromptColorScheme::Monochrome => (
            rgb_hex(0x3F3F46),
            rgb_hex(0xF4F4F5),
            rgb_hex(0x27272A),
            rgb_hex(0xD4D4D8),
            rgb_hex(0x27272A),
            rgb_hex(0xA1A1AA),
            rgb_hex(0xE4E4E7),
        ),
    }
}

fn render_prompt_live_preview(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let p = &settings.prompt;
    let (dir_bg, dir_fg, git_bg, git_fg, dur_bg, meta_fg, accent) = prompt_preview_colors(p.colors);
    let is_blocks = p.fill == PromptFill::Blocks;
    let chip_radius = match p.shape {
        PromptShape::Pill => 99.0,
        PromptShape::Rounded | PromptShape::Chips => 5.0,
        PromptShape::Square | PromptShape::Arrow | PromptShape::Slanted | PromptShape::Fade => 2.0,
    };
    let dir_label = match p.directory_style {
        PromptDirectoryStyle::FullPath => "~/Projects/term-emu",
        PromptDirectoryStyle::FromRepo => "term-emu/crates/term_app",
        PromptDirectoryStyle::LastThree => "Projects/term-emu",
        PromptDirectoryStyle::LastOnly => "term-emu",
    };
    let git_label = match p.git_style {
        PromptGitStyle::Counts => {
            if p.icons {
                " main *2 +1"
            } else {
                "main *2 +1"
            }
        }
        PromptGitStyle::Symbols => "main ✚●",
        PromptGitStyle::Compact => "main*",
        PromptGitStyle::BranchOnly => "main",
        PromptGitStyle::GitParen => "git:(main)",
    };
    let clock_label = match p.clock_style {
        PromptClockStyle::Hour24 => "18:42",
        PromptClockStyle::Hour24WithSeconds => "18:42:09",
        PromptClockStyle::Hour12 => "06:42 PM",
    };
    let sep_str = match p.separators {
        PromptSeparator::Space => " ",
        PromptSeparator::Words => " on ",
        PromptSeparator::Dot => " · ",
        PromptSeparator::Bar => " │ ",
    };
    let glyph = if !p.custom_prompt_glyph.trim().is_empty() {
        p.custom_prompt_glyph.clone()
    } else if p.preset == PromptPreset::RobbyRussell {
        "➜".to_string()
    } else {
        "❯".to_string()
    };

    let render_seg = |seg: PromptSegment| -> (String, Hsla, Hsla) {
        match seg {
            PromptSegment::OsIcon => (
                if p.icons { "" } else { "mac" }.to_string(),
                rgb_hex(0x272B36),
                rgb_hex(0xE2E8F0),
            ),
            PromptSegment::Directory => (
                if p.icons {
                    format!(" {dir_label}")
                } else {
                    dir_label.to_string()
                },
                dir_bg,
                if is_blocks { dir_fg } else { dir_fg },
            ),
            PromptSegment::Git => (git_label.to_string(), git_bg, git_fg),
            PromptSegment::CommandDuration => ("1.4s".to_string(), dur_bg, rgb_hex(0xFBBF24)),
            PromptSegment::NodeVersion => ("v22".to_string(), rgb_hex(0x1E293B), rgb_hex(0x4ADE80)),
            PromptSegment::RustVersion => ("1.86".to_string(), rgb_hex(0x1E293B), rgb_hex(0xFB923C)),
            PromptSegment::PythonVenv => ("venv".to_string(), rgb_hex(0x1E293B), rgb_hex(0xFACC15)),
            PromptSegment::Context => ("justin".to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::ExitStatus => ("✓".to_string(), rgb_hex(0x1E293B), accent),
            PromptSegment::Clock => (clock_label.to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::Host => ("macbook".to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::Shell => ("zsh".to_string(), rgb_hex(0x1E293B), meta_fg),
        }
    };

    let build_row_segs = |segs: &[PromptSegment]| -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (idx, &seg) in segs.iter().enumerate() {
            let (text, bg, fg) = render_seg(seg);
            if idx > 0 && !is_blocks {
                out.push(
                    div()
                        .text_color(tokens.text_faint)
                        .child(sep_str)
                        .into_any_element(),
                );
            }
            if is_blocks {
                out.push(
                    div()
                        .px(px(6.5))
                        .py(px(1.5))
                        .rounded(px(chip_radius))
                        .bg(bg)
                        .text_color(fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                        .into_any_element(),
                );
            } else {
                out.push(
                    div()
                        .text_color(fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                        .into_any_element(),
                );
            }
        }
        out
    };

    let (top_frame, bot_frame) = match p.frame {
        PromptFrame::None => ("", ""),
        PromptFrame::Rounded => ("╭─ ", "╰─ "),
        PromptFrame::Square => ("┌─ ", "└─ "),
    };

    div()
        .w_full()
        .rounded(px(9.0))
        .bg(tokens.term_bg)
        .border_1()
        .border_color(tokens.border_strong)
        .p(px(12.0))
        .font_family(tokens.font_family.clone())
        .text_size(px(11.5))
        .flex()
        .flex_col()
        .gap(px(5.0))
        .when(!p.enabled, |d| d.opacity(0.45))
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
                        .flex_wrap()
                        .items_center()
                        .gap(px(if is_blocks { 4.0 } else { 0.0 }))
                        .when(!top_frame.is_empty(), |d| {
                            d.child(div().text_color(tokens.text_faint).child(top_frame))
                        })
                        .children(build_row_segs(&p.left_segments)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(if is_blocks { 4.0 } else { 0.0 }))
                        .children(build_row_segs(&p.right_segments)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(!bot_frame.is_empty(), |d| {
                    d.child(div().text_color(tokens.text_faint).child(bot_frame))
                })
                .child(div().text_color(accent).font_weight(FontWeight::BOLD).child(glyph))
                .child(div().text_color(tokens.term_fg).child("cargo test --workspace"))
                .child(
                    div()
                        .w(px(6.5))
                        .h(px(13.0))
                        .rounded(px(1.5))
                        .bg(tokens.cursor_color),
                ),
        )
        .into_any_element()
}

fn pill_button(
    id: SharedString,
    label: impl Into<SharedString>,
    selected: bool,
    tokens: &crate::theme::ThemeTokens,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let accent = tokens.accent;
    div()
        .id(id)
        .h(px(25.0))
        .px(px(9.0))
        .rounded(px(6.5))
        .border_1()
        .border_color(if selected {
            accent.opacity(0.65)
        } else {
            tokens.border_subtle
        })
        .when(selected, |d| d.bg(active_bg))
        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .font_weight(if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if selected {
            tokens.text
        } else {
            tokens.text_muted
        })
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

fn render_terminal_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let c = &shell.settings_controls;
    let p = &settings.prompt;
    let active_font = settings.font_family.as_str();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .child(section_block(
            "Typography",
            Some("Pick a curated coding font or enter any macOS monospace font family."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(CURATED_MONO_FONTS.iter().map(|&fam| {
                            let selected = active_font.eq_ignore_ascii_case(fam);
                            pill_button(
                                SharedString::from(format!("font-pill-{fam}")),
                                fam,
                                selected,
                                tokens,
                                cx.listener(move |this, _, window, cx| {
                                    this.mutate_settings(|s| s.font_family = fam.to_string(), cx);
                                    let next = cx.global::<AppThemeState>().settings.clone();
                                    this.settings_controls.sync_from_settings(&next, window, cx);
                                }),
                            )
                        })),
                )
                .child(setting_row(
                    "Custom font family",
                    Some("Falls back gracefully to Menlo if a family is not installed."),
                    tokens,
                    div()
                        .w(px(220.0))
                        .child(Input::new(&c.font_family_input).small())
                        .into_any_element(),
                ))
                .child(slider_grid(
                    vec![
                        (
                            "Font size",
                            format!("{:.1} px", settings.font_size),
                            &c.font_size,
                        ),
                        (
                            "Line height",
                            format!("{:.2}×", settings.line_height_multiplier),
                            &c.line_height,
                        ),
                    ],
                    tokens,
                ))
                .child(setting_row(
                    "Bold as bright colors",
                    None,
                    tokens,
                    Switch::new("toggle-bold-bright")
                        .checked(settings.bold_is_bright)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.bold_is_bright = v, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Native Prompt Studio",
            Some("14 built-in zsh prompt presets rendered natively by TermEmu with zero external plugins."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(render_prompt_live_preview(settings, tokens))
                .child(setting_row(
                    "Enable native zsh prompt",
                    Some("Applies automatically to new zsh panes and reloads immediately on every prompt."),
                    tokens,
                    Switch::new("toggle-native-prompt")
                        .checked(p.enabled)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.prompt.enabled = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Prompt preset"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(PromptPreset::ALL.iter().copied().map(|preset| {
                                    pill_button(
                                        SharedString::from(format!("prompt-preset-{}", preset.label())),
                                        preset.label(),
                                        p.preset == preset,
                                        tokens,
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(|s| s.prompt.apply_preset(preset), cx);
                                        }),
                                    )
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Prompt palette"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(PromptColorScheme::ALL.iter().copied().map(|scheme| {
                                    pill_button(
                                        SharedString::from(format!("prompt-col-{}", scheme.label())),
                                        scheme.label(),
                                        p.colors == scheme,
                                        tokens,
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(|s| s.prompt.colors = scheme, cx);
                                        }),
                                    )
                                })),
                        ),
                )
                .child(setting_row(
                    "Segment fill",
                    None,
                    tokens,
                    segmented_control(
                        "prompt-fill",
                        [
                            ("Blocks", p.fill == PromptFill::Blocks),
                            ("Text", p.fill == PromptFill::Text),
                        ],
                        |this, idx, cx| {
                            let fill = if idx == 0 {
                                PromptFill::Blocks
                            } else {
                                PromptFill::Text
                            };
                            this.mutate_settings(|s| s.prompt.fill = fill, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Segment shape"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(PromptShape::ALL.iter().copied().map(|shape| {
                                    pill_button(
                                        SharedString::from(format!("prompt-shape-{}", shape.label())),
                                        shape.label(),
                                        p.shape == shape,
                                        tokens,
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(|s| s.prompt.shape = shape, cx);
                                        }),
                                    )
                                })),
                        ),
                )
                .child(setting_row(
                    "Frame connectors",
                    None,
                    tokens,
                    segmented_control(
                        "prompt-frame",
                        [
                            ("None", p.frame == PromptFrame::None),
                            ("Rounded", p.frame == PromptFrame::Rounded),
                            ("Square", p.frame == PromptFrame::Square),
                        ],
                        |this, idx, cx| {
                            let frame = match idx {
                                0 => PromptFrame::None,
                                1 => PromptFrame::Rounded,
                                _ => PromptFrame::Square,
                            };
                            this.mutate_settings(|s| s.prompt.frame = frame, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Separators",
                    None,
                    tokens,
                    segmented_control(
                        "prompt-sep",
                        [
                            ("Space", p.separators == PromptSeparator::Space),
                            ("Words", p.separators == PromptSeparator::Words),
                            ("Dot", p.separators == PromptSeparator::Dot),
                            ("Bar", p.separators == PromptSeparator::Bar),
                        ],
                        |this, idx, cx| {
                            let sep = match idx {
                                0 => PromptSeparator::Space,
                                1 => PromptSeparator::Words,
                                2 => PromptSeparator::Dot,
                                _ => PromptSeparator::Bar,
                            };
                            this.mutate_settings(|s| s.prompt.separators = sep, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Git status format"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(PromptGitStyle::ALL.iter().copied().map(|git_style| {
                                    pill_button(
                                        SharedString::from(format!("prompt-git-{}", git_style.label())),
                                        git_style.label(),
                                        p.git_style == git_style,
                                        tokens,
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(|s| s.prompt.git_style = git_style, cx);
                                        }),
                                    )
                                })),
                        ),
                )
                .child(setting_row(
                    "Directory format",
                    None,
                    tokens,
                    segmented_control(
                        "prompt-dir",
                        [
                            ("Full", p.directory_style == PromptDirectoryStyle::FullPath),
                            ("Repo", p.directory_style == PromptDirectoryStyle::FromRepo),
                            ("Last 3", p.directory_style == PromptDirectoryStyle::LastThree),
                            ("Folder", p.directory_style == PromptDirectoryStyle::LastOnly),
                        ],
                        |this, idx, cx| {
                            let ds = match idx {
                                0 => PromptDirectoryStyle::FullPath,
                                1 => PromptDirectoryStyle::FromRepo,
                                2 => PromptDirectoryStyle::LastThree,
                                _ => PromptDirectoryStyle::LastOnly,
                            };
                            this.mutate_settings(|s| s.prompt.directory_style = ds, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Clock format",
                    None,
                    tokens,
                    segmented_control(
                        "prompt-clock",
                        [
                            ("24h", p.clock_style == PromptClockStyle::Hour24),
                            ("24h:ss", p.clock_style == PromptClockStyle::Hour24WithSeconds),
                            ("12h", p.clock_style == PromptClockStyle::Hour12),
                        ],
                        |this, idx, cx| {
                            let cs = match idx {
                                0 => PromptClockStyle::Hour24,
                                1 => PromptClockStyle::Hour24WithSeconds,
                                _ => PromptClockStyle::Hour12,
                            };
                            this.mutate_settings(|s| s.prompt.clock_style = cs, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Prompt icons",
                    Some("Show Nerd Font / OS glyphs beside segments."),
                    tokens,
                    Switch::new("toggle-prompt-icons")
                        .checked(p.icons)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.prompt.icons = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Blank line before prompt",
                    None,
                    tokens,
                    Switch::new("toggle-prompt-blank")
                        .checked(p.blank_line)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.prompt.blank_line = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Custom prompt glyph",
                    Some("Override the default prompt character (e.g. ❯, ➜, λ, $)."),
                    tokens,
                    div()
                        .w(px(140.0))
                        .child(Input::new(&c.prompt_glyph_input).small())
                        .into_any_element(),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text_muted)
                                .child("Active segments (click to toggle)"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(PromptSegment::ALL.iter().copied().map(|seg| {
                                    let on_right_default = matches!(
                                        seg,
                                        PromptSegment::ExitStatus
                                            | PromptSegment::NodeVersion
                                            | PromptSegment::RustVersion
                                            | PromptSegment::PythonVenv
                                            | PromptSegment::Context
                                            | PromptSegment::Clock
                                            | PromptSegment::Host
                                            | PromptSegment::Shell
                                    );
                                    let active = p.left_segments.contains(&seg)
                                        || p.right_segments.contains(&seg);
                                    pill_button(
                                        SharedString::from(format!("prompt-seg-{}", seg.label())),
                                        seg.label(),
                                        active,
                                        tokens,
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(
                                                |s| s.prompt.toggle_segment(seg, on_right_default),
                                                cx,
                                            );
                                        }),
                                    )
                                })),
                        ),
                )
                .into_any_element(),
        ))
        .child(section_block(
            "Cursor, input & links",
            Some("Hold ⌘ over any URL or file:line path in terminal output to preview and click to open."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Cursor shape",
                    None,
                    tokens,
                    segmented_control(
                        "set-cursor",
                        [
                            ("Block", settings.cursor_shape == CursorStyleSetting::Block),
                            ("Beam", settings.cursor_shape == CursorStyleSetting::Beam),
                            (
                                "Underline",
                                settings.cursor_shape == CursorStyleSetting::Underline,
                            ),
                        ],
                        |this, idx, cx| {
                            let shape = match idx {
                                0 => CursorStyleSetting::Block,
                                1 => CursorStyleSetting::Beam,
                                _ => CursorStyleSetting::Underline,
                            };
                            this.mutate_settings(|s| s.cursor_shape = shape, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Cursor blink",
                    Some("Gentle 530ms blink when focused; stays steady while typing."),
                    tokens,
                    Switch::new("toggle-cursor-blink")
                        .checked(settings.cursor_blink)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.cursor_blink = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Bell behavior",
                    None,
                    tokens,
                    segmented_control(
                        "set-bell",
                        [
                            ("Flash", settings.bell_behavior == BellBehavior::VisualFlash),
                            ("Silent", settings.bell_behavior == BellBehavior::Silent),
                        ],
                        |this, idx, cx| {
                            let bell = if idx == 0 {
                                BellBehavior::VisualFlash
                            } else {
                                BellBehavior::Silent
                            };
                            this.mutate_settings(|s| s.bell_behavior = bell, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Confirm multiline paste",
                    Some("Show a quick preview bar before pasting multi-line commands into a shell."),
                    tokens,
                    Switch::new("toggle-confirm-paste")
                        .checked(settings.confirm_multiline_paste)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.confirm_multiline_paste = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Copy on select",
                    Some("Automatically copy highlighted text to the clipboard."),
                    tokens,
                    Switch::new("toggle-copy-on-select")
                        .checked(settings.copy_on_select)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.copy_on_select = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Trim trailing whitespace on copy",
                    Some("Strip trailing spaces at the end of each copied terminal line."),
                    tokens,
                    Switch::new("toggle-trim-copy")
                        .checked(settings.trim_trailing_whitespace)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.trim_trailing_whitespace = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Option as Meta",
                    Some("Send Escape prefix sequences when holding Option."),
                    tokens,
                    Switch::new("toggle-option-meta")
                        .checked(settings.option_as_meta)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.option_as_meta = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Word selection boundaries",
                    Some("Characters that stop double-click word selection."),
                    tokens,
                    div()
                        .w(px(220.0))
                        .child(Input::new(&c.semantic_chars_input).small())
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Scrolling",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Scrollbar visibility",
                    Some("Interactive draggable overlay scrollbar along the right edge."),
                    tokens,
                    segmented_control(
                        "set-scrollbar",
                        [
                            ("Auto", settings.scrollbar_visibility == ScrollbarVisibility::Automatic),
                            ("Always", settings.scrollbar_visibility == ScrollbarVisibility::Always),
                            ("Never", settings.scrollbar_visibility == ScrollbarVisibility::Never),
                        ],
                        |this, idx, cx| {
                            let vis = match idx {
                                0 => ScrollbarVisibility::Automatic,
                                1 => ScrollbarVisibility::Always,
                                _ => ScrollbarVisibility::Never,
                            };
                            this.mutate_settings(|s| s.scrollbar_visibility = vis, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(slider_row(
                    "Scroll speed",
                    format!("{}%", settings.scroll_speed_percent),
                    &c.scroll_speed,
                    tokens,
                ))
                .child(setting_row(
                    "Scroll to bottom on input",
                    None,
                    tokens,
                    Switch::new("toggle-scroll-input")
                        .checked(settings.scroll_to_bottom_on_input)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.scroll_to_bottom_on_input = v, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Shell & lifecycle",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Default shell",
                    Some("Leave blank to use $SHELL (e.g. /bin/zsh or /opt/homebrew/bin/fish)."),
                    tokens,
                    div()
                        .w(px(220.0))
                        .child(Input::new(&c.default_shell_input).small())
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Startup directory",
                    Some("Default working directory for new launches (supports ~)."),
                    tokens,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(180.0)).child(Input::new(&c.startup_dir_input).small()))
                        .child(
                            Button::new("term-browse-startup-dir")
                                .outline()
                                .xsmall()
                                .icon(IconName::FolderOpen)
                                .label("Browse…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_browse_startup_directory(window, cx);
                                })),
                        )
                        .into_any_element(),
                ))
                .child(setting_row(
                    "When shell exits",
                    None,
                    tokens,
                    segmented_control(
                        "set-exit",
                        [
                            ("Clean", settings.close_on_exit == CloseOnExit::CloseIfClean),
                            ("Always", settings.close_on_exit == CloseOnExit::AlwaysClose),
                            ("Keep open", settings.close_on_exit == CloseOnExit::KeepOpen),
                        ],
                        |this, idx, cx| {
                            let mode = match idx {
                                0 => CloseOnExit::CloseIfClean,
                                1 => CloseOnExit::AlwaysClose,
                                _ => CloseOnExit::KeepOpen,
                            };
                            this.mutate_settings(|s| s.close_on_exit = mode, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Confirm before closing active pane",
                    Some("Require a second ⌘W press within 3 seconds when a pane has active input."),
                    tokens,
                    Switch::new("toggle-confirm-close")
                        .checked(settings.confirm_close_running)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.confirm_close_running = v, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .into_any_element()
}

fn omp_switch_row(
    id: &'static str,
    label: &'static str,
    desc: &'static str,
    checked: bool,
    omp_key: &'static str,
    omp_available: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    setting_row(
        label,
        Some(desc),
        tokens,
        Switch::new(id)
            .checked(checked)
            .disabled(!omp_available)
            .on_click(cx.listener(move |this, val: &bool, _, cx| {
                this.set_omp_setting(
                    omp_key,
                    if *val { "true" } else { "false" }.to_string(),
                    label,
                    cx,
                );
            }))
            .into_any_element(),
    )
}

fn omp_pill_group(
    id_prefix: &'static str,
    omp_key: &'static str,
    setting_label: &'static str,
    current: &str,
    options: &[(&'static str, &'static str)],
    omp_available: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(4.0))
        .children(options.iter().map(|&(val, display)| {
            let selected = current.eq_ignore_ascii_case(val);
            pill_button(
                SharedString::from(format!("{id_prefix}-{val}")),
                display,
                selected,
                tokens,
                cx.listener(move |this, _, _, cx| {
                    if omp_available {
                        this.set_omp_setting(omp_key, val.to_string(), setting_label, cx);
                    }
                }),
            )
        }))
        .into_any_element()
}

fn render_provider_settings_matrix_section(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let mappings = all_provider_settings_mappings(settings);
    let support_badge = |level: ProviderSupportLevel| {
        let col = match level {
            ProviderSupportLevel::Native => rgb_hex(0x34D399),
            ProviderSupportLevel::Emulated => rgb_hex(0xE8B968),
            ProviderSupportLevel::Unsupported => rgb_hex(0xF27983),
        };
        div()
            .flex_shrink_0()
            .px(px(5.5))
            .py(px(1.5))
            .rounded_full()
            .bg(col.opacity(0.14))
            .text_size(px(9.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(col)
            .child(level.label())
    };

    let cards = mappings.into_iter().map(|eff| {
        let accent = rgb_hex(eff.kind.accent_hex());
        let rows = eff.rows();
        div()
            .w_full()
            .p(px(11.0))
            .rounded(px(10.0))
            .bg(tokens.pane_bg.opacity(0.55))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(7.0))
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
                            .gap(px(7.0))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(accent),
                            )
                            .child(
                                div()
                                    .text_size(px(12.2))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(eff.kind.display_name()),
                            ),
                    )
                    .child(
                        div()
                            .px(px(6.5))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(accent.opacity(0.14))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent)
                            .child(eff.protocol),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .children(rows.into_iter().map(|row| {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(82.0))
                                    .flex_shrink_0()
                                    .text_size(px(10.8))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text_muted)
                                    .child(row.capability),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text)
                                    .child(row.provider_mechanism.clone()),
                            )
                            .child(support_badge(row.support))
                    })),
            )
    });

    section_block(
        "Standardized Cross-Provider Settings Mapping",
        Some("Live mapping of TermEmu's unified Permissions, Sandbox, Network, Thinking, Model, and MCP settings onto each agent backend."),
        tokens,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(cards)
            .into_any_element(),
    )
    .into_any_element()
}

fn render_provider_onboarding_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let kt = cx.theme().clone();
    let snap = &shell.omp_provider_snapshot;
    let connected_total = snap.connected_count();
    let disabled_list = &shell.omp_live_config.disabled_providers;
    let query = shell.omp_provider_search_query.trim().to_lowercase();
    let active_cat = shell.omp_provider_category;
    let only_connected = shell.omp_provider_only_connected;
    let expanded_id = shell.omp_provider_expanded_id;
    let hover_bg = tokens.hover_bg;

    let filtered: Vec<_> = OMP_PROVIDERS
        .iter()
        .filter(|spec| {
            if let Some(cat) = active_cat
                && spec.category != cat
            {
                return false;
            }
            if only_connected
                && snap.state_for(spec) == OmpProviderConnectionState::NotConfigured
            {
                return false;
            }
            if !query.is_empty() {
                let hay_env = spec
                    .env_vars
                    .iter()
                    .any(|e| e.to_lowercase().contains(&query));
                if !spec.name.to_lowercase().contains(&query)
                    && !spec.id.to_lowercase().contains(&query)
                    && !spec.description.to_lowercase().contains(&query)
                    && !hay_env
                {
                    return false;
                }
            }
            true
        })
        .collect();

    let mut body = div().w_full().flex().flex_col().gap(px(10.0));

    // Fresh-install onboarding banner when no providers are connected yet
    if omp_ok && connected_total == 0 && !shell.omp_providers_loading {
        body = body.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(9.0))
                .bg(rgb_hex(0x38BDF8).opacity(0.10))
                .border_1()
                .border_color(rgb_hex(0x38BDF8).opacity(0.32))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Get started: connect your first provider"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("Sign in via OAuth for Claude, Codex, Gemini, or Copilot, or export any API key below."),
                        ),
                )
                .child(
                    Button::new("prov-onboard-interactive")
                        .primary()
                        .xsmall()
                        .icon(IconName::Terminal)
                        .label("Interactive Login")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.launch_omp_provider_login(None, window, cx);
                        })),
                ),
        );
    }

    // Search + Status Refresh + Category Filter Pills
    body = body
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.0))
                        .child(Input::new(&shell.settings_controls.omp_provider_search_input)),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .h(px(24.0))
                        .rounded_full()
                        .bg(if connected_total > 0 {
                            kt.success.opacity(0.14)
                        } else {
                            tokens.hover_bg.opacity(0.6)
                        })
                        .flex()
                        .items_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if connected_total > 0 {
                            kt.success
                        } else {
                            tokens.text_muted
                        })
                        .child(format!("{connected_total}/{} connected", OMP_PROVIDERS.len())),
                )
                .child(
                    Button::new("prov-refresh")
                        .outline()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label(if shell.omp_providers_loading {
                            "Checking…"
                        } else {
                            "Refresh"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_provider_snapshot_async(cx);
                        })),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(pill_button(
                    "prov-cat-all".into(),
                    "All",
                    active_cat.is_none() && !only_connected,
                    tokens,
                    cx.listener(|this, _, _, cx| {
                        this.omp_provider_category = None;
                        this.omp_provider_only_connected = false;
                        cx.notify();
                    }),
                ))
                .child(pill_button(
                    "prov-cat-connected".into(),
                    "Configured",
                    only_connected,
                    tokens,
                    cx.listener(|this, _, _, cx| {
                        this.omp_provider_only_connected = !this.omp_provider_only_connected;
                        cx.notify();
                    }),
                ))
                .children(OmpProviderCategory::ALL.iter().copied().map(|cat| {
                    pill_button(
                        SharedString::from(format!("prov-cat-{}", cat.label())),
                        cat.label(),
                        active_cat == Some(cat),
                        tokens,
                        cx.listener(move |this, _, _, cx| {
                            this.omp_provider_category = if this.omp_provider_category == Some(cat) {
                                None
                            } else {
                                Some(cat)
                            };
                            cx.notify();
                        }),
                    )
                })),
        );

    // Provider rows
    if filtered.is_empty() {
        body = body.child(
            div()
                .py(px(16.0))
                .text_size(px(12.0))
                .text_color(tokens.text_muted)
                .child("No providers match this filter."),
        );
    } else {
        let rows = filtered.into_iter().map(|spec| {
            let state = snap.state_for(spec);
            let is_disabled = disabled_list
                .iter()
                .any(|p| p.eq_ignore_ascii_case(spec.id));
            let is_expanded = expanded_id == Some(spec.id);
            let accent = rgb_hex(spec.accent_hex);
            let (status_label, status_fg, status_bg) = if is_disabled {
                ("Disabled", tokens.text_faint, tokens.hover_bg.opacity(0.6))
            } else {
                match state {
                    OmpProviderConnectionState::Connected => {
                        ("Connected", kt.success, kt.success.opacity(0.14))
                    }
                    OmpProviderConnectionState::EnvSet => {
                        ("Env set", rgb_hex(0x38BDF8), rgb_hex(0x38BDF8).opacity(0.14))
                    }
                    OmpProviderConnectionState::NotConfigured => {
                        ("Not set", tokens.text_faint, tokens.hover_bg.opacity(0.5))
                    }
                }
            };
            let is_model_provider = !matches!(spec.category, OmpProviderCategory::SearchTools);
            let spec_id = spec.id;
            let login_id = spec.login_id;
            let export_cmd = if !spec.env_vars.is_empty() {
                spec.env_vars
                    .iter()
                    .map(|v| format!("export {v}=\"...\""))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                String::new()
            };

            div()
                .id(SharedString::from(format!("prov-row-{}", spec.id)))
                .w_full()
                .rounded(px(9.0))
                .bg(tokens.pane_bg.opacity(0.45))
                .border_1()
                .border_color(if is_expanded {
                    accent.opacity(0.45)
                } else {
                    tokens.border_subtle
                })
                .px(px(11.0))
                .py(px(8.5))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(7.0))
                                        .bg(accent.opacity(0.15))
                                        .border_1()
                                        .border_color(accent.opacity(0.35))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(render_provider_svg(spec.icon_key, 14.0, accent)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.2))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(tokens.text)
                                                        .child(spec.name),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(tokens.hover_bg.opacity(0.65))
                                                        .text_size(px(9.5))
                                                        .text_color(tokens.text_faint)
                                                        .child(spec.auth_kind.label()),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(1.0))
                                                        .rounded_full()
                                                        .bg(status_bg)
                                                        .text_size(px(9.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(status_fg)
                                                        .child(status_label),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.8))
                                                .text_color(tokens.text_muted)
                                                .child(spec.description),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(login_id.is_some(), |d| {
                                    d.child(
                                        Button::new(SharedString::from(format!(
                                            "prov-login-{}",
                                            spec.id
                                        )))
                                        .primary()
                                        .xsmall()
                                        .icon(IconName::Terminal)
                                        .label("Sign in")
                                        .disabled(!omp_ok)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.launch_omp_provider_login(login_id, window, cx);
                                        })),
                                    )
                                })
                                .when(!spec.env_vars.is_empty(), |d| {
                                    d.child(
                                        Button::new(SharedString::from(format!(
                                            "prov-setup-{}",
                                            spec.id
                                        )))
                                        .outline()
                                        .xsmall()
                                        .label(if is_expanded { "Hide" } else { "Setup" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.omp_provider_expanded_id =
                                                if this.omp_provider_expanded_id == Some(spec_id) {
                                                    None
                                                } else {
                                                    Some(spec_id)
                                                };
                                            cx.notify();
                                        })),
                                    )
                                })
                                .when(is_model_provider, |d| {
                                    d.child(
                                        Switch::new(SharedString::from(format!(
                                            "prov-enable-{}",
                                            spec.id
                                        )))
                                        .checked(!is_disabled)
                                        .disabled(!omp_ok)
                                        .on_click(cx.listener(move |this, val: &bool, _, cx| {
                                            this.toggle_omp_disabled_provider(spec_id, *val, cx);
                                        })),
                                    )
                                }),
                        ),
                )
                .when(is_expanded, |d| {
                    let cmd_copy = export_cmd.clone();
                    d.child(
                        div()
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(tokens.border_subtle.opacity(0.7))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.8))
                                    .text_color(tokens.text_muted)
                                    .child(format!(
                                        "Add to your shell profile (~/.zshrc) or launch environment, then click Refresh:"
                                    )),
                            )
                            .when(!export_cmd.is_empty(), |el| {
                                el.child(
                                    div()
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(7.0))
                                        .rounded(px(6.5))
                                        .bg(if tokens.is_dark {
                                            rgb_hex(0x0D0F12)
                                        } else {
                                            tokens.hover_bg.opacity(0.75)
                                        })
                                        .border_1()
                                        .border_color(tokens.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.8))
                                                .text_color(tokens.text)
                                                .child(export_cmd.clone()),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "prov-copy-{}",
                                                    spec.id
                                                )))
                                                .cursor_pointer()
                                                .px(px(7.0))
                                                .py(px(3.0))
                                                .rounded(px(5.0))
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.2))
                                                .text_color(tokens.text_muted)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        gpui_kit::ClipboardItem::new_string(
                                                            cmd_copy.clone(),
                                                        ),
                                                    );
                                                    this.omp_config_status = Some((
                                                        format!("Copied {spec_id} env snippet"),
                                                        false,
                                                    ));
                                                    cx.notify();
                                                }))
                                                .child(Icon::new(IconName::Copy).size(px(11.0)))
                                                .child("Copy"),
                                        ),
                                )
                            }),
                    )
                })
                .into_any_element()
        });
        body = body.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(rows),
        );
    }

    section_block(
        "Provider Setup & Onboarding",
        Some("Connect any OMP provider via OAuth sign-in or environment API keys. Status is read safely via `omp usage --redact` and `omp models` — no secrets are stored in TermEmu."),
        tokens,
        body.into_any_element(),
    )
}

fn render_all_omp_tab(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let entries = &shell.omp_live_config.entries;
    let total_count = entries.len();
    let modified_count = entries.iter().filter(|e| e.is_overridden).count();
    let query = shell.omp_all_search_query.trim().to_lowercase();
    let only_modified = shell.omp_all_only_modified;
    let type_filter = shell.omp_all_type_filter;
    let auto_expand = !query.is_empty() || only_modified || type_filter.is_some();

    let mut groups: BTreeMap<&str, Vec<&OmpConfigEntry>> = BTreeMap::new();
    let mut matched_count = 0usize;
    for entry in entries {
        if only_modified && !entry.is_overridden {
            continue;
        }
        if let Some(tf) = type_filter
            && entry.value_type != tf
        {
            continue;
        }
        if !query.is_empty()
            && !entry.key.to_lowercase().contains(&query)
            && !entry.description.to_lowercase().contains(&query)
        {
            continue;
        }
        matched_count += 1;
        groups.entry(entry.namespace.as_str()).or_default().push(entry);
    }

    let hover_bg = tokens.hover_bg;
    let type_pills: &[(Option<OmpValueType>, &'static str)] = &[
        (None, "Any"),
        (Some(OmpValueType::Boolean), "bool"),
        (Some(OmpValueType::Number), "num"),
        (Some(OmpValueType::Enum), "enum"),
        (Some(OmpValueType::String), "str"),
        (Some(OmpValueType::Array), "array"),
        (Some(OmpValueType::Record), "record"),
    ];

    let header_bar = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.0))
                        .child(Input::new(&shell.settings_controls.omp_all_search_input)),
                )
                .child(pill_button(
                    "omp-all-filter-all".into(),
                    if total_count > 0 {
                        "All"
                    } else {
                        "Loading…"
                    },
                    !only_modified,
                    tokens,
                    cx.listener(|this, _, _, cx| {
                        this.omp_all_only_modified = false;
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .id("omp-all-filter-modified")
                        .cursor_pointer()
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(6.5))
                        .bg(if only_modified {
                            tokens.active_bg
                        } else {
                            tokens.hover_bg.opacity(0.45)
                        })
                        .border_1()
                        .border_color(if only_modified {
                            tokens.accent.opacity(0.50)
                        } else {
                            tokens.border_subtle
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .font_weight(if only_modified {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if only_modified {
                            tokens.text
                        } else {
                            tokens.text_muted
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.omp_all_only_modified = !this.omp_all_only_modified;
                            cx.notify();
                        }))
                        .child(format!("Modified ({modified_count})")),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .children(type_pills.iter().map(|&(tf, label)| {
                            pill_button(
                                SharedString::from(format!("omp-all-type-{label}")),
                                label,
                                type_filter == tf,
                                tokens,
                                cx.listener(move |this, _, _, cx| {
                                    this.omp_all_type_filter = tf;
                                    cx.notify();
                                }),
                            )
                        })),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_color(tokens.text_faint)
                        .child(format!("{matched_count} / {total_count} keys · {} groups", groups.len())),
                ),
        );

    let mut group_els: Vec<AnyElement> = Vec::with_capacity(groups.len());
    let mut rendered_rows = 0usize;
    const MAX_AUTO_EXPANDED_ROWS: usize = 160;

    for (ns, items) in groups {
        let ns_owned = ns.to_string();
        let ns_mod = items.iter().filter(|e| e.is_overridden).count();
        let expanded = shell.omp_all_expanded_groups.contains(ns)
            || (auto_expand && rendered_rows < MAX_AUTO_EXPANDED_ROWS);
        if expanded {
            rendered_rows += items.len();
        }
        let ns_toggle = ns_owned.clone();

        let mut card = div()
            .id(SharedString::from(format!("omp-ns-{ns_owned}")))
            .w_full()
            .rounded(px(10.0))
            .bg(tokens.pane_bg.opacity(0.45))
            .border_1()
            .border_color(tokens.border_subtle)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("omp-ns-hdr-{ns_owned}")))
                    .cursor_pointer()
                    .h(px(34.0))
                    .px(px(12.0))
                    .hover(move |s| s.bg(hover_bg.opacity(0.6)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.omp_all_expanded_groups.remove(&ns_toggle) {
                            this.omp_all_expanded_groups.insert(ns_toggle.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(ns_owned.clone()),
                            )
                            .when(ns_mod > 0, |d| {
                                d.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(tokens.accent.opacity(0.16))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.accent)
                                        .child(format!("{ns_mod} modified")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child(format!("{}", items.len())),
                    ),
            );

        if expanded {
            let rows_el = div()
                .w_full()
                .border_t_1()
                .border_color(tokens.border_subtle.opacity(0.75))
                .px(px(12.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(items.into_iter().map(|entry| {
                    render_omp_dynamic_entry_row(shell, entry, omp_ok, tokens, cx)
                }));
            card = card.child(rows_el);
        }
        group_els.push(card.into_any_element());
    }

    let list_body = if total_count == 0 {
        div()
            .py(px(28.0))
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .child(if omp_ok {
                "Click Sync to load all OMP settings from `omp config list --json`."
            } else {
                "OMP binary not found. Set OMP binary path under Chat & General."
            })
            .into_any_element()
    } else if group_els.is_empty() {
        div()
            .py(px(28.0))
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .child("No OMP settings match the current filter.")
            .into_any_element()
    } else {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(group_els)
            .when(auto_expand && rendered_rows >= MAX_AUTO_EXPANDED_ROWS, |d| {
                d.child(
                    div()
                        .pt(px(4.0))
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint)
                        .child("Narrow your search or click collapsed namespaces to view more matches."),
                )
            })
            .into_any_element()
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(section_block(
            "All OMP Settings",
            Some("Live schema loaded directly from `omp config list --json` and `~/.omp/agent/config.yml`. Every key supports editing and resetting to OMP's default."),
            tokens,
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(header_bar)
                .child(list_body)
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_omp_dynamic_entry_row(
    shell: &ShellView,
    entry: &OmpConfigEntry,
    omp_ok: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let is_editing = shell.omp_all_editing_key.as_deref() == Some(entry.key.as_str());
    let key_for_bool = entry.key.clone();
    let key_for_edit = entry.key.clone();
    let key_for_reset = entry.key.clone();
    let key_for_save = entry.key.clone();
    let edit_val_init = entry.edit_value();
    let display_val = entry.display_value();
    let is_overridden = entry.is_overridden;
    let entry_type = entry.value_type;
    let hover_bg = tokens.hover_bg;

    let control: AnyElement = if entry_type == OmpValueType::Boolean {
        Switch::new(SharedString::from(format!("omp-dyn-sw-{}", entry.key)))
            .checked(entry.as_bool())
            .disabled(!omp_ok)
            .on_click(cx.listener(move |this, val: &bool, _, cx| {
                this.set_omp_dynamic_setting(
                    key_for_bool.clone(),
                    if *val { "true" } else { "false" }.to_string(),
                    cx,
                );
            }))
            .into_any_element()
    } else {
        let key_open = key_for_edit.clone();
        let val_open = edit_val_init.clone();
        div()
            .id(SharedString::from(format!("omp-dyn-val-{}", entry.key)))
            .cursor_pointer()
            .max_w(px(230.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(5.5))
            .bg(if is_editing {
                tokens.active_bg
            } else {
                tokens.hover_bg.opacity(0.65)
            })
            .border_1()
            .border_color(if is_editing {
                tokens.accent.opacity(0.60)
            } else {
                tokens.border_subtle
            })
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(5.0))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !omp_ok {
                    return;
                }
                if this.omp_all_editing_key.as_deref() == Some(key_open.as_str()) {
                    this.omp_all_editing_key = None;
                    this.omp_all_edit_error = None;
                } else {
                    this.omp_all_editing_key = Some(key_open.clone());
                    this.omp_all_edit_error = None;
                    this.settings_controls.omp_all_edit_input.update(cx, |s, cx| {
                        s.set_value(val_open.clone(), window, cx);
                    });
                    if entry_type == OmpValueType::Enum {
                        this.probe_omp_enum_async(key_open.clone(), cx);
                    }
                }
                cx.notify();
            }))
            .child(
                div()
                    .truncate()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.8))
                    .text_color(tokens.text)
                    .child(display_val),
            )
            .child(
                Icon::new(if is_editing {
                    IconName::X
                } else {
                    IconName::Pencil
                })
                .size(px(10.0))
                .text_color(tokens.text_faint),
            )
            .into_any_element()
    };

    let mut row = div()
        .w_full()
        .py(px(6.0))
        .border_b_1()
        .border_color(tokens.border_subtle.opacity(0.45))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(entry.key.clone()),
                                )
                                .child(
                                    div()
                                        .px(px(4.5))
                                        .py(px(0.5))
                                        .rounded(px(4.0))
                                        .bg(tokens.hover_bg.opacity(0.55))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.2))
                                        .text_color(tokens.text_faint)
                                        .child(entry_type.short_label()),
                                )
                                .when(is_overridden, |d| {
                                    d.child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(0.5))
                                            .rounded_full()
                                            .bg(tokens.accent.opacity(0.16))
                                            .text_size(px(9.2))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.accent)
                                            .child("Modified"),
                                    )
                                }),
                        )
                        .when(!entry.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(10.6))
                                    .text_color(tokens.text_muted)
                                    .child(entry.description.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(control)
                        .when(is_overridden, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("omp-dyn-rst-{}", entry.key)))
                                    .cursor_pointer()
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(5.0))
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reset_omp_dynamic_setting(key_for_reset.clone(), cx);
                                    }))
                                    .child(
                                        Icon::new(IconName::RotateCcw)
                                            .size(px(11.0))
                                            .text_color(tokens.text_faint),
                                    ),
                            )
                        }),
                ),
        );

    if is_editing {
        let enum_loading = shell.omp_enum_loading_keys.contains(&entry.key);
        let enum_opts = shell
            .omp_enum_options_cache
            .get(&entry.key)
            .cloned()
            .unwrap_or_default();
        let current_raw = entry.edit_value();
        let err_msg = shell.omp_all_edit_error.clone();
        let key_save_btn = key_for_save.clone();

        row = row.child(
            div()
                .w_full()
                .pt(px(4.0))
                .pl(px(8.0))
                .border_l_2()
                .border_color(tokens.accent.opacity(0.45))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when(entry_type == OmpValueType::Enum && enum_loading, |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child("Loading allowed values…"),
                    )
                })
                .when(!enum_opts.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(enum_opts.into_iter().map(|opt| {
                                let selected = current_raw.eq_ignore_ascii_case(&opt);
                                let key_opt = key_for_save.clone();
                                let opt_val = opt.clone();
                                pill_button(
                                    SharedString::from(format!("omp-dyn-opt-{}-{opt}", entry.key)),
                                    SharedString::from(opt),
                                    selected,
                                    tokens,
                                    cx.listener(move |this, _, _, cx| {
                                        this.set_omp_dynamic_setting(
                                            key_opt.clone(),
                                            opt_val.clone(),
                                            cx,
                                        );
                                    }),
                                )
                            })),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(Input::new(&shell.settings_controls.omp_all_edit_input)),
                        )
                        .child(
                            Button::new(SharedString::from(format!("omp-dyn-save-{}", entry.key)))
                                .primary()
                                .xsmall()
                                .label("Save")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let val = this
                                        .settings_controls
                                        .omp_all_edit_input
                                        .read(cx)
                                        .value()
                                        .to_string();
                                    this.set_omp_dynamic_setting(key_save_btn.clone(), val, cx);
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("omp-dyn-cancel-{}", entry.key)))
                                .outline()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.omp_all_editing_key = None;
                                    this.omp_all_edit_error = None;
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(err_msg, |d, msg| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb_hex(0xFCA5A5))
                            .child(msg),
                    )
                }),
        );
    }

    row.into_any_element()
}

fn card_divider(tokens: &crate::theme::ThemeTokens) -> AnyElement {
    div()
        .h(px(1.0))
        .w_full()
        .bg(tokens.border_subtle.opacity(0.75))
        .into_any_element()
}

fn footnote_lines(lines: &[&'static str], tokens: &crate::theme::ThemeTokens) -> AnyElement {
    div()
        .px(px(6.0))
        .pt(px(2.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .children(lines.iter().map(|line| {
            div()
                .text_size(px(11.0))
                .line_height(px(16.0))
                .text_color(tokens.text_faint)
                .child(*line)
        }))
        .into_any_element()
}


fn render_agent_layout_preset_wireframe(
    style: AgentChatStyle,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let is_dark = tokens.is_dark;
    let bg = match style {
        AgentChatStyle::Console => {
            if is_dark {
                mix_hsla(tokens.term_bg, Hsla::black(), 0.35)
            } else {
                mix_hsla(tokens.term_bg, tokens.text, 0.06)
            }
        }
        AgentChatStyle::Zen => tokens.term_bg.opacity(0.65),
        _ => tokens.term_bg,
    };
    let accent = tokens.accent;
    let line_hi = tokens.text.opacity(if is_dark { 0.58 } else { 0.52 });
    let line_mid = tokens.text_muted.opacity(if is_dark { 0.45 } else { 0.40 });
    let line_lo = tokens.text_faint.opacity(if is_dark { 0.42 } else { 0.35 });
    let surface = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.07)
    } else {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.60)
    };

    let body: AnyElement = match style {
        AgentChatStyle::Reader => div()
            .w_full()
            .h_full()
            .px(px(14.0))
            .py(px(7.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .w(gpui_kit::relative(0.84))
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .child(div().w_full().h(px(1.5)).bg(accent.opacity(0.75)))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.72))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(line_hi),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(1.0))
                            .bg(tokens.border_subtle),
                    )
                    .child(
                        div()
                            .w(gpui_kit::relative(0.92))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(line_mid),
                    )
                    .child(
                        div()
                            .w(gpui_kit::relative(0.68))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(line_lo),
                    ),
            )
            .child(
                div()
                    .w(gpui_kit::relative(0.55))
                    .h(px(3.0))
                    .rounded_full()
                    .bg(accent.opacity(0.32)),
            )
            .into_any_element(),
        AgentChatStyle::Spine => div()
            .w_full()
            .h_full()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_stretch()
            .gap(px(7.0))
            .child(
                div()
                    .w(px(8.0))
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .py(px(2.0))
                    .child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .bottom(px(3.0))
                            .left(px(3.25))
                            .w(px(1.5))
                            .bg(accent.opacity(0.45)),
                    )
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(
                        div()
                            .w(px(5.5))
                            .h(px(5.5))
                            .rounded_full()
                            .bg(tokens.text_muted),
                    )
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded_full()
                            .bg(line_hi),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .py(px(2.5))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.72))
                            .h(px(4.5))
                            .rounded(px(2.0))
                            .bg(line_hi),
                    )
                    .child(
                        div()
                            .w(gpui_kit::relative(0.56))
                            .h(px(4.0))
                            .rounded(px(2.0))
                            .bg(accent.opacity(0.38)),
                    )
                    .child(
                        div()
                            .w(gpui_kit::relative(0.88))
                            .h(px(4.0))
                            .rounded(px(2.0))
                            .bg(line_mid),
                    ),
            )
            .into_any_element(),
        AgentChatStyle::Console => div()
            .w_full()
            .h_full()
            .px(px(8.0))
            .py(px(6.0))
            .font_family(tokens.ui_mono.clone())
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(8.0))
                    .child(div().text_color(accent).child("❯"))
                    .child(div().text_color(tokens.text).truncate().child("refactor")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(7.5))
                    .child(div().text_color(accent.opacity(0.85)).child("[bash]"))
                    .child(div().text_color(tokens.text_muted).truncate().child("cargo test")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(div().w(gpui_kit::relative(0.90)).h(px(2.5)).bg(line_mid))
                    .child(div().w(gpui_kit::relative(0.64)).h(px(2.5)).bg(line_lo)),
            )
            .into_any_element(),
        AgentChatStyle::Messenger => div()
            .w_full()
            .h_full()
            .px(px(8.0))
            .py(px(7.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .w(gpui_kit::relative(0.56))
                            .h(px(12.0))
                            .rounded(px(6.0))
                            .bg(accent.opacity(0.28))
                            .border_1()
                            .border_color(accent.opacity(0.45)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w(px(10.0))
                            .h(px(10.0))
                            .rounded_full()
                            .bg(line_hi.opacity(0.85)),
                    )
                    .child(
                        div()
                            .w(gpui_kit::relative(0.64))
                            .h(px(16.0))
                            .rounded(px(6.0))
                            .bg(surface)
                            .border_1()
                            .border_color(tokens.border_subtle),
                    ),
            )
            .child(
                div()
                    .pl(px(15.0))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.42))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(accent.opacity(0.22)),
                    ),
            )
            .into_any_element(),
        AgentChatStyle::Studio => div()
            .w_full()
            .h_full()
            .px(px(7.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .w_full()
                    .rounded(px(4.5))
                    .bg(surface)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(6.0))
                            .px(px(4.0))
                            .border_b_1()
                            .border_color(tokens.border_subtle)
                            .bg(accent.opacity(0.14))
                            .flex()
                            .items_center()
                            .child(div().w(px(18.0)).h(px(2.0)).rounded_full().bg(accent.opacity(0.75))),
                    )
                    .child(
                        div()
                            .p(px(4.0))
                            .child(div().w(gpui_kit::relative(0.68)).h(px(3.0)).rounded_full().bg(line_hi)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .rounded(px(4.5))
                    .bg(surface)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(div().w(gpui_kit::relative(0.82)).h(px(3.0)).rounded_full().bg(line_mid))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.52))
                            .h(px(6.0))
                            .rounded(px(2.5))
                            .border_1()
                            .border_color(accent.opacity(0.40))
                            .bg(accent.opacity(0.12)),
                    ),
            )
            .into_any_element(),
        AgentChatStyle::SplitColumn => div()
            .w_full()
            .h_full()
            .flex()
            .items_stretch()
            .font_family(tokens.ui_mono.clone())
            .child(
                div()
                    .w(px(28.0))
                    .h_full()
                    .px(px(4.0))
                    .py(px(6.0))
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .bg(surface.opacity(0.60))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .text_size(px(6.8))
                    .child(div().text_color(accent).child("YOU"))
                    .child(div().text_color(tokens.text_faint).child("TOOL"))
                    .child(div().text_color(tokens.text_muted).child("AI")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(6.0))
                    .py(px(7.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(div().w(gpui_kit::relative(0.76)).h(px(3.5)).rounded_full().bg(line_hi))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.64))
                            .h(px(7.0))
                            .rounded(px(2.5))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .bg(surface),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .child(div().w(gpui_kit::relative(0.92)).h(px(3.0)).rounded_full().bg(line_mid))
                            .child(div().w(gpui_kit::relative(0.58)).h(px(3.0)).rounded_full().bg(line_lo)),
                    ),
            )
            .into_any_element(),
        AgentChatStyle::Notebook => div()
            .w_full()
            .h_full()
            .px(px(7.0))
            .py(px(6.0))
            .font_family(tokens.ui_mono.clone())
            .flex()
            .flex_col()
            .gap(px(4.5))
            .child(
                div()
                    .w_full()
                    .rounded(px(3.0))
                    .bg(surface)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .overflow_hidden()
                    .flex()
                    .items_stretch()
                    .child(div().w(px(2.5)).bg(accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(5.0))
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().text_size(px(6.8)).text_color(accent).child("In[1]"))
                            .child(div().flex_1().h(px(3.0)).rounded_full().bg(line_hi)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .px(px(5.0))
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().text_size(px(6.8)).text_color(tokens.text_faint).child("Out[1]"))
                            .child(div().flex_1().h(px(3.0)).rounded_full().bg(line_mid)),
                    )
                    .child(div().w(gpui_kit::relative(0.70)).h(px(2.5)).rounded_full().bg(line_lo)),
            )
            .into_any_element(),
        AgentChatStyle::Zen => div()
            .w_full()
            .h_full()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(7.0))
            .child(
                div()
                    .w(gpui_kit::relative(0.66))
                    .pl(px(6.0))
                    .border_l_1()
                    .border_color(accent.opacity(0.55))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.78))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(line_hi.opacity(0.75)),
                    ),
            )
            .child(
                div()
                    .w(gpui_kit::relative(0.74))
                    .flex()
                    .flex_col()
                    .gap(px(3.5))
                    .child(div().w_full().h(px(2.5)).rounded_full().bg(line_mid.opacity(0.70)))
                    .child(div().w(gpui_kit::relative(0.58)).h(px(2.5)).rounded_full().bg(line_lo.opacity(0.60))),
            )
            .into_any_element(),
    };

    div()
        .w_full()
        .h(px(62.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(tokens.border_subtle)
        .overflow_hidden()
        .child(body)
        .into_any_element()
}

fn render_agent_layout_preset_gallery(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let accent = tokens.accent;

    let rows: Vec<AnyElement> = AgentChatStyle::ALL
        .chunks(4)
        .map(|chunk| {
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(8.0))
                .children(chunk.iter().copied().map(|style| {
                    let active = settings.agent_chat_style == style;
                    div()
                        .id(SharedString::from(format!("agent-preset-{:?}", style)))
                        .flex_1()
                        .min_w_0()
                        .p(px(8.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if active {
                            accent.opacity(0.82)
                        } else {
                            tokens.border_subtle
                        })
                        .bg(if active {
                            active_bg
                        } else {
                            tokens.hover_bg.opacity(0.24)
                        })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.mutate_settings(|s| style.apply_preset_to(s), cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        }))
                        .child(render_agent_layout_preset_wireframe(style, tokens))
                        .child(
                            div()
                                .px(px(1.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if active {
                                                    tokens.text
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .truncate()
                                                .child(style.label()),
                                        )
                                        .when(active, |el| {
                                            el.child(
                                                div()
                                                    .w(px(15.0))
                                                    .h(px(15.0))
                                                    .rounded_full()
                                                    .bg(accent.opacity(0.20))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        Icon::new(IconName::Check)
                                                            .size(px(9.5))
                                                            .text_color(accent),
                                                    ),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .line_height(px(13.0))
                                        .child(style.tagline()),
                                ),
                        )
                }))
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(rows)
        .into_any_element()
}

fn render_agent_appearance_preview(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let is_dark = tokens.is_dark;
    let base_bg = tokens.term_bg.opacity(0.92);
    let chat_style = settings.agent_chat_style;
    let uses_mono = settings.agent_font_style.uses_mono(chat_style);
    let font_sz = (settings.agent_font_size - 2.0).clamp(10.0, 13.5);
    let inner_max_w = match settings.agent_transcript_width {
        AgentTranscriptWidth::Focused => px(320.0),
        AgentTranscriptWidth::Balanced => px(390.0),
        AgentTranscriptWidth::Wide => px(460.0),
        AgentTranscriptWidth::Full => px(560.0),
    };
    let gap_px = match settings.agent_density {
        AgentDensity::Compact => 4.0,
        AgentDensity::Comfortable => 7.0,
        AgentDensity::Spacious => 11.0,
    };
    let composer_shape = settings.agent_composer_shape;
    let composer_layout = settings.agent_composer_layout;
    let is_full_extended = composer_shape == AgentComposerShape::FullExtended;
    let is_chat_bubble = composer_shape == AgentComposerShape::ChatBubble;
    let framed_tools = settings.agent_tool_visual_style == AgentToolVisualStyle::FramedCards
        || settings.agent_tool_display == AgentToolDisplay::DetailedCards;
    let mini_composer_bg = match composer_shape {
        AgentComposerShape::FullExtended => {
            if is_dark {
                mix_hsla(tokens.term_bg, rgb_hex(0x181A1E), 0.58).opacity(0.96)
            } else {
                Hsla::white().opacity(0.96)
            }
        }
        AgentComposerShape::ChatBubble => {
            if is_dark {
                mix_hsla(rgb_hex(0x17191D), tokens.accent, 0.055).opacity(0.92)
            } else {
                mix_hsla(Hsla::white(), tokens.accent, 0.035).opacity(0.95)
            }
        }
        AgentComposerShape::FloatingCard | AgentComposerShape::DockedFlat => {
            if is_dark {
                rgb_hex(0x16181B).opacity(0.90)
            } else {
                Hsla::white().opacity(0.92)
            }
        }
    };
    let mini_model_pill = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .when(settings.agent_show_provider_icon, |p| {
            p.child(
                div()
                    .w(px(15.0))
                    .h(px(15.0))
                    .rounded_full()
                    .bg(rgb_hex(0x38BDF8).opacity(0.20))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(render_provider_svg("google", 9.5, rgb_hex(0x38BDF8))),
            )
        })
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child("Gemini 4 Neon"),
        )
        .child(
            div()
                .text_size(px(9.5))
                .text_color(rgb_hex(0xF59E0B))
                .child("high"),
        );
    let mini_send_btn = div()
        .w(px(18.0))
        .h(px(18.0))
        .rounded_full()
        .bg(if is_dark {
            rgb_hex(0xEDEDEB)
        } else {
            rgb_hex(0x181A1C)
        })
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(IconName::ArrowUp)
                .size(px(10.0))
                .text_color(if is_dark {
                    rgb_hex(0x141517)
                } else {
                    Hsla::white()
                }),
        );
    let mini_input_placeholder = div()
        .text_size(px(10.0))
        .text_color(tokens.text_faint)
        .child("Ask anything…");
    let (mini_composer_body, mini_bubble_footer): (AnyElement, Option<AnyElement>) =
        match composer_layout {
            AgentComposerLayout::Standard => (
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(mini_input_placeholder)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(mini_model_pill)
                            .child(mini_send_btn),
                    )
                    .into_any_element(),
                None,
            ),
            AgentComposerLayout::BubbleInline => (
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
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .bg(Hsla::white().opacity(if is_dark { 0.07 } else { 0.06 }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::Plus)
                                            .size(px(9.0))
                                            .text_color(tokens.text_muted),
                                    ),
                            )
                            .child(mini_input_placeholder),
                    )
                    .child(mini_send_btn)
                    .into_any_element(),
                Some(
                    div()
                        .w_full()
                        .pt(px(4.0))
                        .px(px(if is_full_extended { 0.0 } else { 4.0 }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(mini_model_pill)
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(tokens.text_faint)
                                .child("main"),
                        )
                        .into_any_element(),
                ),
            ),
            AgentComposerLayout::TopToolbar => (
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .pb(px(5.0))
                            .border_b_1()
                            .border_color(tokens.border_subtle.opacity(0.65))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(mini_model_pill)
                            .child(
                                div()
                                    .w(px(10.0))
                                    .h(px(10.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(tokens.accent.opacity(0.75)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(mini_input_placeholder)
                            .child(mini_send_btn),
                    )
                    .into_any_element(),
                None,
            ),
        };
    let mini_shimmer_inset = match composer_shape {
        AgentComposerShape::FullExtended => 0.0,
        AgentComposerShape::DockedFlat => 4.0,
        AgentComposerShape::FloatingCard => 8.0,
        AgentComposerShape::ChatBubble => 14.0,
    };
    let (mini_box_footer, mini_outer_footer) = if is_full_extended {
        (mini_bubble_footer, None)
    } else {
        (None, mini_bubble_footer)
    };
    let mini_composer_box = div()
        .relative()
        .w_full()
        .bg(mini_composer_bg)
        .when(is_full_extended, |d| {
            d.rounded_b(px(11.0))
                .border_t_1()
                .border_color(tokens.accent.opacity(0.35))
                .shadow(top_dock_shadows(is_dark))
                .px(px(16.0))
                .py(px(9.0))
        })
        .when(!is_full_extended, |d| {
            let r = match composer_shape {
                AgentComposerShape::ChatBubble => {
                    (settings.agent_composer_radius * 0.85).clamp(10.0, 22.0)
                }
                AgentComposerShape::FloatingCard | AgentComposerShape::DockedFlat => {
                    (settings.agent_composer_radius * 0.78).clamp(0.0, 20.0)
                }
                AgentComposerShape::FullExtended => 0.0,
            };
            d.px(px(if is_chat_bubble { 12.0 } else { 10.0 }))
                .py(px(7.0))
                .rounded(px(r))
                .border_1()
                .border_color(tokens.border_subtle)
                .when(composer_shape == AgentComposerShape::FloatingCard, |el| {
                    el.shadow(floating_shadows())
                })
                .when(is_chat_bubble, |el| {
                    el.shadow(bubble_composer_shadows(is_dark))
                })
        })
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(mini_shimmer_inset))
                .right(px(mini_shimmer_inset))
                .h(px(2.0))
                .overflow_hidden()
                .when(!is_full_extended, |d| d.rounded_full())
                .child(render_streaming_shimmer_bar(1.9, tokens, 2.0, false)),
        )
        .child(
            div()
                .w_full()
                .when(is_full_extended, |d| d.max_w(inner_max_w).mx_auto())
                .flex()
                .flex_col()
                .child(mini_composer_body)
                .when_some(mini_box_footer, |el, footer| el.child(footer)),
        )
        .into_any_element();
    let (in_col_composer, full_bleed_composer) = if is_full_extended {
        (None, Some(mini_composer_box))
    } else {
        (Some(mini_composer_box), None)
    };

    div()
        .relative()
        .w_full()
        .rounded(px(12.0))
        .bg(base_bg)
        .border_1()
        .border_color(tokens.border_strong)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .absolute()
                .inset_0()
                .child(render_ambient_agent_backdrop(
                    0.0,
                    false,
                    tokens,
                    settings.agent_backdrop_style,
                    true,
                    true,
                )),
        )
        // Mini agent header bar
        .child(
            div()
                .h(px(32.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(tokens.border_subtle)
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
                            Icon::new(IconName::Cpu)
                                .size(px(11.5))
                                .text_color(tokens.accent),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("Live Agent Preview"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.8))
                                .text_color(tokens.text_faint)
                                .child(format!(
                                    "{} · {} · {}",
                                    settings.agent_chat_style.label(),
                                    composer_shape.label(),
                                    composer_layout.label()
                                )),
                        )
                        .child(
                            Button::new("reset-agent-appearance-defaults")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RotateCcw)
                                .label("Reset Agent Defaults")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.mutate_settings(
                                        |s| s.reset_agent_appearance_defaults(),
                                        cx,
                                    );
                                    let next = cx.global::<AppThemeState>().settings.clone();
                                    this.settings_controls
                                        .sync_from_settings(&next, window, cx);
                                })),
                        ),
                ),
        )
        // Mini transcript area
        .child({
            let user_text = "Refactor model picker & icons";
            let work_text = if settings.agent_fold_work {
                "Worked for 12.4s · +3"
            } else {
                "Read agent_pane.rs · 24ms"
            };
            let reply_text = "Updated the model & provider selector with colored badges and zero scroll-yank.";
            let work_icons = div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    Icon::new(IconName::Brain)
                        .size(px(11.0))
                        .text_color(rgb_hex(0xD4A263)),
                )
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(11.0))
                        .text_color(tokens.accent),
                )
                .child(
                    Icon::new(IconName::SquareTerminal)
                        .size(px(11.0))
                        .text_color(tokens.accent),
                );
            let card_surface = if is_dark {
                mix_hsla(tokens.term_bg, Hsla::white(), 0.05)
            } else {
                mix_hsla(tokens.term_bg, Hsla::white(), 0.65)
            };
            let preview_turns: AnyElement = match chat_style {
                AgentChatStyle::Reader => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap_px))
                    .child(div().w_full().h(px(1.5)).bg(tokens.accent.opacity(0.65)))
                    .child(match settings.agent_user_bubble_style {
                        AgentUserBubbleStyle::RightPill => div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(10.0))
                                    .bg(Hsla::white().opacity(if is_dark { 0.08 } else { 0.55 }))
                                    .border_1()
                                    .border_color(tokens.border_subtle)
                                    .text_size(px(font_sz))
                                    .text_color(tokens.text)
                                    .child(user_text),
                            )
                            .into_any_element(),
                        AgentUserBubbleStyle::EditorialLeft => div()
                            .w_full()
                            .px(px(9.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(Hsla::white().opacity(if is_dark { 0.06 } else { 0.45 }))
                            .border_l_2()
                            .border_color(tokens.accent)
                            .text_size(px(font_sz))
                            .text_color(tokens.text)
                            .child(user_text)
                            .into_any_element(),
                        AgentUserBubbleStyle::MinimalText => div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(font_sz))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(tokens.accent),
                            )
                            .child(user_text)
                            .into_any_element(),
                        AgentUserBubbleStyle::ConsoleRule => div()
                            .w_full()
                            .py(px(4.5))
                            .border_t_1()
                            .border_b_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(font_sz))
                            .text_color(tokens.text)
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(">"),
                            )
                            .child(user_text)
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .when(framed_tools, |d| {
                                d.px(px(8.0))
                                    .py(px(4.5))
                                    .rounded(px(7.0))
                                    .bg(Hsla::black().opacity(if is_dark { 0.28 } else { 0.05 }))
                                    .border_1()
                                    .border_color(tokens.border_subtle)
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px((font_sz - 1.0).max(9.5)))
                            .text_color(tokens.text_muted)
                            .child(work_icons)
                            .child(work_text),
                    )
                    .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
                    .child(
                        div()
                            .text_size(px(font_sz))
                            .text_color(tokens.text)
                            .child(reply_text),
                    )
                    .into_any_element(),
                AgentChatStyle::Spine => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap_px))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(tokens.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(font_sz))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .child(user_text),
                            ),
                    )
                    .child(
                        div()
                            .ml(px(3.0))
                            .pl(px(11.0))
                            .border_l_2()
                            .border_color(tokens.accent.opacity(0.45))
                            .when(framed_tools, |d| {
                                d.py(px(4.0))
                                    .pr(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(card_surface)
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px((font_sz - 1.0).max(9.5)))
                            .text_color(tokens.text_muted)
                            .child(work_icons)
                            .child(work_text),
                    )
                    .child(
                        div()
                            .ml(px(3.0))
                            .pl(px(11.0))
                            .border_l_2()
                            .border_color(rgb_hex(0x5EB878).opacity(0.55))
                            .text_size(px(font_sz))
                            .text_color(tokens.text)
                            .child(reply_text),
                    )
                    .into_any_element(),
                AgentChatStyle::Console => div()
                    .w_full()
                    .rounded(px(6.0))
                    .bg(if is_dark {
                        mix_hsla(tokens.term_bg, Hsla::black(), 0.32)
                    } else {
                        mix_hsla(tokens.term_bg, tokens.text, 0.05)
                    })
                    .px(px(10.0))
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(gap_px.min(6.0)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(font_sz - 0.5))
                            .child(div().text_color(tokens.accent).child("❯"))
                            .child(div().text_color(tokens.text).child(user_text)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px((font_sz - 1.2).max(9.5)))
                            .child(div().text_color(tokens.accent.opacity(0.85)).child("[tool]"))
                            .child(div().text_color(tokens.text_muted).child(work_text)),
                    )
                    .child(
                        div()
                            .text_size(px(font_sz - 0.5))
                            .text_color(tokens.text)
                            .child(reply_text),
                    )
                    .into_any_element(),
                AgentChatStyle::Messenger => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap_px))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(6.0))
                                    .rounded(px(12.0))
                                    .bg(tokens.accent.opacity(0.22))
                                    .border_1()
                                    .border_color(tokens.accent.opacity(0.45))
                                    .text_size(px(font_sz))
                                    .text_color(tokens.text)
                                    .child(user_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .bg(tokens.accent.opacity(0.20))
                                    .border_1()
                                    .border_color(tokens.accent.opacity(0.45))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(8.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child("A"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.5))
                                    .child(
                                        div()
                                            .px(px(10.0))
                                            .py(px(6.0))
                                            .rounded(px(11.0))
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .text_size(px(font_sz))
                                            .text_color(tokens.text)
                                            .child(reply_text),
                                    )
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px((font_sz - 1.5).max(9.0)))
                                            .text_color(tokens.text_muted)
                                            .child(work_icons)
                                            .child(work_text),
                                    ),
                            ),
                    )
                    .into_any_element(),
                AgentChatStyle::Studio => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap_px))
                    .child(
                        div()
                            .w_full()
                            .rounded(px(8.0))
                            .bg(card_surface)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.5))
                                    .border_b_1()
                                    .border_color(tokens.border_subtle)
                                    .bg(tokens.accent.opacity(0.10))
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child("PROMPT"),
                            )
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .text_size(px(font_sz))
                                    .text_color(tokens.text)
                                    .child(user_text),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .rounded(px(8.0))
                            .bg(card_surface)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.5))
                                    .border_b_1()
                                    .border_color(tokens.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_muted)
                                            .child("ASSISTANT"),
                                    )
                                    .child(work_icons),
                            )
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(3.5))
                                            .rounded(px(5.0))
                                            .bg(tokens.active_bg)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .text_size(px((font_sz - 1.2).max(9.0)))
                                            .text_color(tokens.text_muted)
                                            .child(work_text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(font_sz))
                                            .text_color(tokens.text)
                                            .child(reply_text),
                                    ),
                            ),
                    )
                    .into_any_element(),
                AgentChatStyle::SplitColumn => div()
                    .w_full()
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_stretch()
                            .border_b_1()
                            .border_color(tokens.border_subtle)
                            .child(
                                div()
                                    .w(px(58.0))
                                    .px(px(7.0))
                                    .py(px(6.0))
                                    .border_r_1()
                                    .border_color(tokens.border_subtle)
                                    .bg(card_surface)
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child("YOU"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .text_size(px(font_sz))
                                    .text_color(tokens.text)
                                    .child(user_text),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_stretch()
                            .child(
                                div()
                                    .w(px(58.0))
                                    .px(px(7.0))
                                    .py(px(6.0))
                                    .border_r_1()
                                    .border_color(tokens.border_subtle)
                                    .bg(card_surface)
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(9.0))
                                    .text_color(tokens.text_faint)
                                    .child("AI"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.5))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px((font_sz - 1.2).max(9.0)))
                                            .text_color(tokens.text_muted)
                                            .child(work_icons)
                                            .child(work_text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(font_sz))
                                            .text_color(tokens.text)
                                            .child(reply_text),
                                    ),
                            ),
                    )
                    .into_any_element(),
                AgentChatStyle::Notebook => div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap_px.min(6.0)))
                    .child(
                        div()
                            .w_full()
                            .rounded(px(5.0))
                            .bg(card_surface)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .items_stretch()
                            .child(div().w(px(3.0)).bg(tokens.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.accent)
                                            .child("In [1]:"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(font_sz))
                                            .text_color(tokens.text)
                                            .child(user_text),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .px(px(9.0))
                            .py(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.5))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(tokens.text_faint)
                                            .child("Out[1]:"),
                                    )
                                    .child(work_icons)
                                    .child(
                                        div()
                                            .text_size(px((font_sz - 1.2).max(9.0)))
                                            .text_color(tokens.text_muted)
                                            .child(work_text),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(font_sz))
                                    .text_color(tokens.text)
                                    .child(reply_text),
                            ),
                    )
                    .into_any_element(),
                AgentChatStyle::Zen => div()
                    .w_full()
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(gap_px + 2.0))
                    .child(
                        div()
                            .pl(px(10.0))
                            .border_l_1()
                            .border_color(tokens.accent.opacity(0.55))
                            .text_size(px(font_sz))
                            .text_color(tokens.text_muted)
                            .child(user_text),
                    )
                    .child(
                        div()
                            .text_size(px((font_sz - 1.5).max(9.0)))
                            .text_color(tokens.text_faint)
                            .child(work_text),
                    )
                    .child(
                        div()
                            .text_size(px(font_sz))
                            .text_color(tokens.text)
                            .child(reply_text),
                    )
                    .into_any_element(),
            };

            let show_tape_strip = settings.agent_show_live_workers
                && settings.agent_subagent_dock_style == AgentSubagentDockStyle::TapeStrip;
            let show_subagent_pills = settings.agent_show_live_workers
                && settings.agent_subagent_dock_style == AgentSubagentDockStyle::CompactPills;
            let show_context_progress = matches!(
                settings.agent_context_bar_style,
                AgentContextBarStyle::ProgressBar | AgentContextBarStyle::Both
            ) || (settings.agent_show_context_line
                && settings.agent_context_bar_style != AgentContextBarStyle::Hidden
                && settings.agent_context_bar_style != AgentContextBarStyle::RingChip);

            div()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .when(uses_mono, |d| d.font_family(tokens.ui_mono.clone()))
                .child(
                    div()
                        .w_full()
                        .max_w(inner_max_w)
                        .mx_auto()
                        .flex()
                        .flex_col()
                        .gap(px(gap_px))
                        .child(preview_turns)
                        // Mini Subagent Tape Strip preview
                        .when(show_tape_strip, |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_stretch()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(7.0))
                                            .py(px(4.5))
                                            .rounded(px(6.0))
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(4.0))
                                                            .child(
                                                                div()
                                                                    .w(px(5.0))
                                                                    .h(px(5.0))
                                                                    .rounded_full()
                                                                    .bg(rgb_hex(0x4ADE80)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .font_family(tokens.ui_mono.clone())
                                                                    .text_size(px(8.8))
                                                                    .text_color(tokens.text)
                                                                    .child("Explore"),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(8.2))
                                                            .text_color(tokens.text_faint)
                                                            .child("4.2s"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(2.0))
                                                    .rounded_full()
                                                    .bg(rgb_hex(0x4ADE80).opacity(0.65)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(7.0))
                                            .py(px(4.5))
                                            .rounded(px(6.0))
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.accent.opacity(0.45))
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(4.0))
                                                            .child(
                                                                div()
                                                                    .w(px(5.0))
                                                                    .h(px(5.0))
                                                                    .rounded_full()
                                                                    .bg(tokens.accent),
                                                            )
                                                            .child(
                                                                div()
                                                                    .font_family(tokens.ui_mono.clone())
                                                                    .text_size(px(8.8))
                                                                    .text_color(tokens.text)
                                                                    .child("Verify"),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(8.2))
                                                            .text_color(tokens.accent)
                                                            .child("live"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(2.0))
                                                    .rounded_full()
                                                    .bg(Hsla::white().opacity(0.10))
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(gpui_kit::relative(0.62))
                                                            .rounded_full()
                                                            .bg(tokens.accent),
                                                    ),
                                            ),
                                    ),
                            )
                        })
                        // Mini Subagent Compact Pills preview
                        .when(show_subagent_pills, |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .px(px(6.5))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(8.5))
                                            .text_color(tokens.text_muted)
                                            .child(
                                                div()
                                                    .w(px(4.5))
                                                    .h(px(4.5))
                                                    .rounded_full()
                                                    .bg(rgb_hex(0x4ADE80)),
                                            )
                                            .child("Explore 4.2s"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.5))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(card_surface)
                                            .border_1()
                                            .border_color(tokens.accent.opacity(0.45))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(8.5))
                                            .text_color(tokens.text)
                                            .child(
                                                div()
                                                    .w(px(4.5))
                                                    .h(px(4.5))
                                                    .rounded_full()
                                                    .bg(tokens.accent),
                                            )
                                            .child("Verify · live"),
                                    ),
                            )
                        })
                        // Mini Context Progress Bar
                        .when(show_context_progress, |el| {
                            el.child(
                                div()
                                    .pt(px(2.0))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(8.5))
                                            .text_color(tokens.text_faint)
                                            .child("14%"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .h(px(2.5))
                                            .rounded_full()
                                            .bg(Hsla::white().opacity(if is_dark { 0.10 } else { 0.14 }))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui_kit::relative(0.28))
                                                    .rounded_full()
                                                    .bg(tokens.accent),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(8.5))
                                            .text_color(tokens.text_faint)
                                            .child("1M"),
                                    ),
                            )
                        })
                        // Mini Composer silhouette (in-column when not FullExtended)
                        .when_some(in_col_composer, |el, box_el| {
                            el.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .child(box_el)
                                    .when_some(mini_outer_footer, |d, footer| d.child(footer)),
                            )
                        }),
                )
        })
        .when_some(full_bleed_composer, |el, box_el| el.child(box_el))
        .when(
            settings.agent_status_bar_style == AgentStatusBarStyle::DockedFooter,
            |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(5.0))
                        .border_t_1()
                        .border_color(tokens.border_subtle)
                        .bg(if is_dark {
                            mix_hsla(tokens.term_bg, Hsla::black(), 0.25).opacity(0.92)
                        } else {
                            mix_hsla(tokens.term_bg, tokens.text, 0.04).opacity(0.95)
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(9.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_color(tokens.text_muted)
                                .child("Gemini 4 Neon")
                                .child(div().text_color(tokens.text_faint).child("·"))
                                .child(div().text_color(tokens.accent).child("main")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(settings.agent_show_token_counts, |d| {
                                    d.child(
                                        div()
                                            .text_color(tokens.text_faint)
                                            .child("↓ 14.2k  ↑ 3.8k"),
                                    )
                                })
                                .when(settings.agent_show_session_cost, |d| {
                                    d.child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb_hex(0x4ADE80))
                                            .child("$0.42"),
                                    )
                                }),
                        ),
                )
            },
        )
        .into_any_element()
}

fn render_composer_shape_mini_preview(
    shape: AgentComposerShape,
    is_dark: bool,
    tokens: &crate::theme::ThemeTokens,
    selected: bool,
) -> AnyElement {
    let shell_bg = tokens.term_bg;
    let card_bg = if is_dark {
        rgb_hex(0x212429)
    } else {
        Hsla::white()
    };
    let line_c = if is_dark {
        Hsla::white().opacity(0.16)
    } else {
        Hsla::black().opacity(0.14)
    };
    let accent = tokens.accent;
    let border_c = if selected {
        accent.opacity(0.70)
    } else {
        tokens.border_strong
    };

    div()
        .w(px(92.0))
        .h(px(52.0))
        .rounded(px(7.0))
        .bg(shell_bg)
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_between()
        // Mini transcript lines
        .child(
            div()
                .px(px(8.0))
                .pt(px(6.0))
                .flex()
                .flex_col()
                .gap(px(3.5))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_end()
                        .child(div().w(px(32.0)).h(px(4.5)).rounded_full().bg(line_c)),
                )
                .child(div().w(px(52.0)).h(px(3.5)).rounded_full().bg(line_c.opacity(0.75)))
                .child(div().w(px(38.0)).h(px(3.5)).rounded_full().bg(line_c.opacity(0.55))),
        )
        // Mini chat box silhouette
        .child(match shape {
            AgentComposerShape::FullExtended => div()
                .relative()
                .w_full()
                .h(px(20.0))
                .rounded_b(px(6.0))
                .bg(card_bg)
                .border_t_1()
                .border_color(accent.opacity(0.55))
                .shadow(top_dock_shadows(is_dark))
                .px(px(7.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(1.5))
                        .bg(accent.opacity(0.85)),
                )
                .child(div().w(px(34.0)).h(px(3.5)).rounded_full().bg(line_c))
                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(accent))
                .into_any_element(),
            AgentComposerShape::ChatBubble => div()
                .w_full()
                .px(px(7.0))
                .pb(px(5.0))
                .child(
                    div()
                        .w_full()
                        .h(px(17.0))
                        .rounded_full()
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_c)
                        .shadow(bubble_composer_shadows(is_dark))
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().w(px(32.0)).h(px(3.5)).rounded_full().bg(line_c))
                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(accent)),
                )
                .into_any_element(),
            AgentComposerShape::FloatingCard => div()
                .w_full()
                .px(px(7.0))
                .pb(px(5.0))
                .child(
                    div()
                        .w_full()
                        .h(px(18.0))
                        .rounded(px(6.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_c)
                        .shadow(floating_shadows())
                        .px(px(5.0))
                        .py(px(3.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(div().w(px(34.0)).h(px(3.0)).rounded_full().bg(line_c))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().w(px(18.0)).h(px(3.5)).rounded_full().bg(line_c))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(accent)),
                        ),
                )
                .into_any_element(),
            AgentComposerShape::DockedFlat => div()
                .w_full()
                .px(px(7.0))
                .pb(px(5.0))
                .child(
                    div()
                        .w_full()
                        .h(px(17.0))
                        .rounded(px(3.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_c)
                        .px(px(5.0))
                        .py(px(3.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(div().w(px(34.0)).h(px(3.0)).rounded_full().bg(line_c))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().w(px(18.0)).h(px(3.5)).rounded_full().bg(line_c))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(accent)),
                        ),
                )
                .into_any_element(),
        })
        .into_any_element()
}

fn render_composer_layout_mini_preview(
    layout: AgentComposerLayout,
    is_dark: bool,
    tokens: &crate::theme::ThemeTokens,
    selected: bool,
) -> AnyElement {
    let shell_bg = tokens.term_bg;
    let card_bg = if is_dark {
        rgb_hex(0x212429)
    } else {
        Hsla::white()
    };
    let line_c = if is_dark {
        Hsla::white().opacity(0.18)
    } else {
        Hsla::black().opacity(0.15)
    };
    let pill_c = if is_dark {
        Hsla::white().opacity(0.24)
    } else {
        Hsla::black().opacity(0.18)
    };
    let accent = tokens.accent;
    let border_c = if selected {
        accent.opacity(0.70)
    } else {
        tokens.border_strong
    };

    div()
        .w(px(110.0))
        .h(px(48.0))
        .rounded(px(7.0))
        .bg(shell_bg)
        .border_1()
        .border_color(border_c)
        .p(px(6.0))
        .flex()
        .flex_col()
        .justify_center()
        .child(match layout {
            AgentComposerLayout::Standard => div()
                .w_full()
                .h(px(32.0))
                .rounded(px(6.0))
                .bg(card_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .px(px(6.0))
                .py(px(5.0))
                .flex()
                .flex_col()
                .justify_between()
                .child(div().w(px(52.0)).h(px(3.5)).rounded_full().bg(line_c))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(pill_c))
                                .child(div().w(px(28.0)).h(px(6.0)).rounded_full().bg(pill_c)),
                        )
                        .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(accent)),
                )
                .into_any_element(),
            AgentComposerLayout::BubbleInline => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.5))
                .child(
                    div()
                        .w_full()
                        .h(px(20.0))
                        .rounded_full()
                        .bg(card_bg)
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(pill_c))
                                .child(div().w(px(42.0)).h(px(3.5)).rounded_full().bg(line_c)),
                        )
                        .child(div().w(px(9.0)).h(px(9.0)).rounded_full().bg(accent)),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().w(px(26.0)).h(px(4.5)).rounded_full().bg(pill_c))
                        .child(div().w(px(18.0)).h(px(4.0)).rounded_full().bg(line_c)),
                )
                .into_any_element(),
            AgentComposerLayout::TopToolbar => div()
                .w_full()
                .h(px(34.0))
                .rounded(px(6.0))
                .bg(card_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .px(px(6.0))
                .py(px(4.0))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .pb(px(3.5))
                        .border_b_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().w(px(30.0)).h(px(5.0)).rounded_full().bg(pill_c))
                        .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(line_c)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().w(px(46.0)).h(px(3.5)).rounded_full().bg(line_c))
                        .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(accent)),
                )
                .into_any_element(),
        })
        .into_any_element()
}

fn render_agent_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let kt = cx.theme().clone();
    let c = &shell.settings_controls;
    let omp = &shell.omp_live_config;
    let infra = &shell.isolation_infra;
    let omp_bin = resolve_omp_binary(settings.agent_omp_binary.as_deref());
    let omp_ok = omp_bin.is_some();
    let installed_agents_count = AgentKind::ALL
        .iter()
        .filter(|&&k| resolve_agent_binary(k, settings.agent_binary_override(k)).is_some())
        .count();
    let active_tab = shell.agent_settings_tab;

    let cwd = shell.workspace.focused_cwd();
    let mut mcp_servers = discover_mcp_servers_with_enabled(
        Some(&cwd),
        &settings.agent_custom_mcp_servers,
        &settings.agent_disabled_mcp_servers,
        &settings.agent_enabled_mcp_servers,
    );
    mcp_servers.extend(build_isolation_mcp_servers(
        settings.agent_attach_layerfs_mcp,
        settings.agent_layerfs_mcp_admin,
        settings.agent_attach_sandbox_mgmt_mcp,
        settings.agent_attach_sandbox_runtime_mcp,
        settings.agent_attach_sandbox_obs_mcp,
    ));
    let enabled_mcp = mcp_servers.iter().filter(|s| s.enabled).count();
    let config_path_for_open = omp.config_path.clone();

    let tab_bar = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .p(px(3.0))
                .rounded(px(9.0))
                .bg(settings_recessed_bg(tokens))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(2.0))
                .children(AgentSettingsTab::ALL.iter().copied().map(|tab| {
                    let selected = tab == active_tab;
                    let active_bg = mix_hsla(
                        tokens.active_bg,
                        tokens.accent,
                        if tokens.is_dark { 0.14 } else { 0.08 },
                    );
                    let hover_bg = tokens.hover_bg;
                    let border_subtle = tokens.border_subtle;
                    div()
                        .id(SharedString::from(format!("agent-subtab-{}", tab.label())))
                        .cursor_pointer()
                        .h(px(27.0))
                        .px(px(10.0))
                        .rounded(px(6.5))
                        .when(selected, |d| {
                            d.bg(active_bg)
                                .border_1()
                                .border_color(mix_hsla(border_subtle, tokens.accent, 0.25))
                        })
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected {
                            tokens.text
                        } else {
                            tokens.text_muted
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.agent_settings_tab = tab;
                            cx.notify();
                        }))
                        .child(
                            Icon::new(tab.icon())
                                .size(px(12.0))
                                .text_color(if selected {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(tab.label())
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(8.0))
                        .h(px(23.0))
                        .rounded_full()
                        .bg(if installed_agents_count > 0 {
                            kt.success.opacity(0.14)
                        } else {
                            kt.warning.opacity(0.16)
                        })
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if installed_agents_count > 0 {
                            kt.success
                        } else {
                            kt.warning
                        })
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(if installed_agents_count > 0 {
                                    kt.success
                                } else {
                                    kt.warning
                                }),
                        )
                        .child(if installed_agents_count > 0 {
                            format!(
                                "{installed_agents_count}/{} agents · {enabled_mcp} MCP",
                                AgentKind::ALL.len()
                            )
                        } else {
                            "No agents found".to_string()
                        }),
                )
                .child(
                    Button::new("agent-cfg-refresh")
                        .icon(IconName::RefreshCw)
                        .outline()
                        .xsmall()
                        .label(if shell.omp_config_loading {
                            "Syncing…"
                        } else {
                            "Sync"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh_agent_config_async(window, cx);
                        })),
                )
                .child(
                    Button::new("agent-open-now")
                        .primary()
                        .xsmall()
                        .icon(IconName::Cpu)
                        .label("Open Agent")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_omp_agent(window, cx);
                        })),
                ),
        );

    let tab_body: AnyElement = match active_tab {
        // ── TAB 1: Chat & General (matches Screenshot 11.32.52 & 11.33.18 PM!) ──
        AgentSettingsTab::Chat => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(section_block(
                        "Default",
                        None,
                        tokens,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(setting_row(
                                "Interface mode",
                                Some("What agent blocks (⇧⌘A) and typing `claude`, `agy`, `codex`, `pi`, or `omp` open. Switch any time with `/cli` or `/acp`."),
                                tokens,
                                segmented_control(
                                    "agent-interface-mode",
                                    [
                                        (
                                            "Visual Agent",
                                            settings.agent_interface_mode
                                                == AgentInterfaceMode::AcpFrontend,
                                        ),
                                        (
                                            "CLI Terminal",
                                            settings.agent_interface_mode
                                                == AgentInterfaceMode::CliTerminal,
                                        ),
                                    ],
                                    |this, idx, cx| {
                                        let mode = if idx == 0 {
                                            AgentInterfaceMode::AcpFrontend
                                        } else {
                                            AgentInterfaceMode::CliTerminal
                                        };
                                        this.mutate_settings(|s| s.agent_interface_mode = mode, cx);
                                    },
                                    tokens,
                                    cx,
                                ),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Default coding agent",
                                Some("Used when opening a new agent pane via ⇧⌘A or the toolbar. All 5 share the exact same visual surface."),
                                tokens,
                                segmented_control(
                                    "agent-default-kind",
                                    [
                                        ("OMP", settings.agent_default_kind == AgentKind::Omp),
                                        ("Claude", settings.agent_default_kind == AgentKind::ClaudeCode),
                                        ("Agy", settings.agent_default_kind == AgentKind::Antigravity),
                                        ("Codex", settings.agent_default_kind == AgentKind::Codex),
                                        ("Pi", settings.agent_default_kind == AgentKind::Pi),
                                    ],
                                    |this, idx, cx| {
                                        let kind = match idx {
                                            0 => AgentKind::Omp,
                                            1 => AgentKind::ClaudeCode,
                                            2 => AgentKind::Antigravity,
                                            3 => AgentKind::Codex,
                                            _ => AgentKind::Pi,
                                        };
                                        this.mutate_settings(|s| s.agent_default_kind = kind, cx);
                                    },
                                    tokens,
                                    cx,
                                ),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Agent opens",
                                Some("Where a new agent block goes."),
                                tokens,
                                segmented_control(
                                    "agent-open-placement",
                                    [
                                        (
                                            "Split",
                                            settings.agent_open_placement
                                                == AgentOpenPlacement::Split,
                                        ),
                                        (
                                            "Replace",
                                            settings.agent_open_placement
                                                == AgentOpenPlacement::Replace,
                                        ),
                                        (
                                            "New tab",
                                            settings.agent_open_placement
                                                == AgentOpenPlacement::NewTab,
                                        ),
                                    ],
                                    |this, idx, cx| {
                                        let p = match idx {
                                            0 => AgentOpenPlacement::Split,
                                            1 => AgentOpenPlacement::Replace,
                                            _ => AgentOpenPlacement::NewTab,
                                        };
                                        this.mutate_settings(|s| s.agent_open_placement = p, cx);
                                    },
                                    tokens,
                                    cx,
                                ),
                            ))
                            .into_any_element(),
                    ))
                    .child(footnote_lines(
                        &["Agent opens: Replace takes the tab's only pane when it is a shell idle at its prompt, and splits otherwise."],
                        tokens,
                    )),
            )
            .child(
                section_block(
                    "Coding Agents & Binary Paths",
                    Some("All 5 agents render inside TermEmu's unified visual surface. Leave binary paths blank to auto-detect on PATH."),
                    tokens,
                    {
                        let agent_rows = [
                            (AgentKind::Omp, &c.agent_omp_binary_input),
                            (AgentKind::ClaudeCode, &c.agent_claude_binary_input),
                            (AgentKind::Antigravity, &c.agent_antigravity_binary_input),
                            (AgentKind::Codex, &c.agent_codex_binary_input),
                            (AgentKind::Pi, &c.agent_pi_binary_input),
                        ];
                        let mut col = div().flex().flex_col().gap(px(4.0));
                        for (idx, (kind, input_entity)) in agent_rows.into_iter().enumerate() {
                            if idx > 0 {
                                col = col.child(card_divider(tokens));
                            }
                            let resolved = resolve_agent_binary(
                                kind,
                                settings.agent_binary_override(kind),
                            );
                            let installed = resolved.is_some();
                            let accent = rgb_hex(kind.accent_hex());
                            let sub = if let Some(p) = resolved {
                                format!("{} · {}", kind.protocol_label(), p.display())
                            } else {
                                format!(
                                    "{} · `{}` not found on PATH",
                                    kind.protocol_label(),
                                    kind.cli_binary_name()
                                )
                            };
                            col = col.child(
                                div()
                                    .py(px(6.0))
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
                                            .gap(px(9.0))
                                            .child(
                                                div()
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded(px(6.5))
                                                    .bg(accent.opacity(0.14))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .child(
                                                        crate::provider_assets::render_provider_svg(
                                                            kind.brand_icon_key(),
                                                            13.0,
                                                            accent,
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(1.5))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .child(
                                                                div()
                                                                    .text_size(px(12.5))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(tokens.text)
                                                                    .child(kind.display_name()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .px(px(5.5))
                                                                    .py(px(1.0))
                                                                    .rounded_full()
                                                                    .bg(if installed {
                                                                        kt.success.opacity(0.14)
                                                                    } else {
                                                                        tokens.hover_bg
                                                                    })
                                                                    .text_size(px(9.8))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(if installed {
                                                                        kt.success
                                                                    } else {
                                                                        tokens.text_faint
                                                                    })
                                                                    .child(if installed {
                                                                        "Installed"
                                                                    } else {
                                                                        "Not found"
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.8))
                                                            .text_color(tokens.text_muted)
                                                            .truncate()
                                                            .child(sub),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(210.0))
                                                    .child(Input::new(input_entity)),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "agent-open-kind-{}",
                                                    kind.short_name()
                                                )))
                                                .outline()
                                                .xsmall()
                                                .label("Open")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_agent_kind(kind, window, cx);
                                                })),
                                            ),
                                    ),
                            );
                        }
                        col.into_any_element()
                    },
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(section_block(
                        "Chat",
                        None,
                        tokens,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .pb(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .child("Agent layout preset"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_muted)
                                                    .child("Pick one of 8 curated conversation layouts (Editorial, Timeline, Terminal, Dialogue, Cards, Ledger, Cells, Whisper)."),
                                            ),
                                    )
                                    .child(render_agent_layout_preset_gallery(settings, tokens, cx)),
                            )
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Fold work",
                                Some("Groups omp's tool calls and thoughts under a \"Worked for 1m 20s\" row, one line per step."),
                                tokens,
                                Switch::new("agent-fold-work")
                                    .checked(settings.agent_fold_work)
                                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                                        let val = *v;
                                        this.mutate_settings(|s| s.agent_fold_work = val, cx);
                                    }))
                                    .into_any_element(),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Fold finished work",
                                Some("Finished work shows only its heading and tool icons; click it to list the steps."),
                                tokens,
                                Switch::new("agent-fold-finished-work")
                                    .checked(settings.agent_fold_finished_work)
                                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                                        let val = *v;
                                        this.mutate_settings(
                                            |s| s.agent_fold_finished_work = val,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Fold thinking",
                                Some("Reads a thought as a \"Thought\" row that opens into its full reasoning."),
                                tokens,
                                Switch::new("agent-fold-thinking")
                                    .checked(settings.agent_fold_thinking)
                                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                                        let val = *v;
                                        this.mutate_settings(|s| s.agent_fold_thinking = val, cx);
                                    }))
                                    .into_any_element(),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_slider_row(
                                "Thought lines",
                                Some("How many lines a folded thinking step shows before it's cut off."),
                                format!("{} lines", settings.agent_thought_lines),
                                &c.agent_thought_lines,
                                !settings.agent_fold_thinking,
                                tokens,
                            ))
                            .child(card_divider(tokens))
                            .child(setting_slider_row(
                                "Visible chats",
                                Some("Recent user turns kept rendered in long conversations; earlier turns collapse above."),
                                format!("{} turns", settings.agent_visible_turns),
                                &c.agent_visible_turns,
                                false,
                                tokens,
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Context line",
                                Some("The line along the top of omp's composer that fills as the conversation uses its context window; a click on it shows what fills it. Off, the composer draws none."),
                                tokens,
                                Switch::new("agent-context-line")
                                    .checked(settings.agent_show_context_line)
                                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                                        let val = *v;
                                        this.mutate_settings(
                                            |s| s.agent_show_context_line = val,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                            ))
                            .child(card_divider(tokens))
                            .child(setting_row(
                                "Keep composer open",
                                Some("omp's composer stays open in full when you move to another pane."),
                                tokens,
                                Switch::new("agent-keep-composer-open")
                                    .checked(settings.agent_keep_composer_open)
                                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                                        let val = *v;
                                        this.mutate_settings(
                                            |s| s.agent_keep_composer_open = val,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                            ))
                            .into_any_element(),
                    ))
                    .child(footnote_lines(
                        &[
                            "Fold work: Off, each call shows on its own.",
                            "Fold thinking: Off, its steps show in full.",
                            "Keep composer open: Off, it folds to one row — the session's name, active model and usage — giving its room to the conversation.",
                        ],
                        tokens,
                    )),
            )
            .into_any_element(),

        // ── TAB 2: Dedicated Agent Appearance Settings + Live Preview ────
        AgentSettingsTab::Appearance => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(render_agent_appearance_preview(settings, tokens, cx))
            .child(section_block(
                "Agent layout presets",
                Some("Switch between 8 radically distinct conversation layouts, spacing rhythms, tool styles, and composer shapes."),
                tokens,
                render_agent_layout_preset_gallery(settings, tokens, cx),
            ))
            .child(section_block(
                "Chat Box & Layout",
                Some("Choose the composer container silhouette and internal arrangement of controls."),
                tokens,
                {
                    let is_dark = tokens.is_dark;
                    let hover_bg = tokens.hover_bg;
                    let active_bg = tokens.active_bg;
                    let accent = tokens.accent;
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child("Chat box style"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(tokens.text_muted)
                                                .child("Switch between floating glass card, full-extended dock with top drop shadow, rounded chat bubble, or flat bar."),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_stretch()
                                        .gap(px(8.0))
                                        .children(AgentComposerShape::ALL.iter().copied().map(
                                            |shape| {
                                                let selected =
                                                    settings.agent_composer_shape == shape;
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "composer-shape-card-{}",
                                                        shape.label()
                                                    )))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .p(px(8.0))
                                                    .rounded(px(9.0))
                                                    .border_1()
                                                    .border_color(if selected {
                                                        accent.opacity(0.75)
                                                    } else {
                                                        tokens.border_subtle
                                                    })
                                                    .bg(if selected {
                                                        active_bg
                                                    } else {
                                                        gpui_kit::transparent_black()
                                                    })
                                                    .when(!selected, |d| {
                                                        d.hover(move |s| s.bg(hover_bg))
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.mutate_settings(
                                                            |s| s.agent_composer_shape = shape,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(render_composer_shape_mini_preview(
                                                        shape, is_dark, tokens, selected,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .font_weight(if selected {
                                                                FontWeight::SEMIBOLD
                                                            } else {
                                                                FontWeight::MEDIUM
                                                            })
                                                            .text_color(if selected {
                                                                tokens.text
                                                            } else {
                                                                tokens.text_muted
                                                            })
                                                            .child(shape.label()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(tokens.text_faint)
                                                            .child(shape.description()),
                                                    )
                                            },
                                        )),
                                ),
                        )
                        .child(card_divider(tokens))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child("Chat box layout"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(tokens.text_muted)
                                                .child("Arrange the text input, model controls, and Send button inside the chat box."),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_stretch()
                                        .gap(px(8.0))
                                        .children(AgentComposerLayout::ALL.iter().copied().map(
                                            |layout| {
                                                let selected =
                                                    settings.agent_composer_layout == layout;
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "composer-layout-card-{}",
                                                        layout.label()
                                                    )))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .p(px(8.0))
                                                    .rounded(px(9.0))
                                                    .border_1()
                                                    .border_color(if selected {
                                                        accent.opacity(0.75)
                                                    } else {
                                                        tokens.border_subtle
                                                    })
                                                    .bg(if selected {
                                                        active_bg
                                                    } else {
                                                        gpui_kit::transparent_black()
                                                    })
                                                    .when(!selected, |d| {
                                                        d.hover(move |s| s.bg(hover_bg))
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.mutate_settings(
                                                            |s| s.agent_composer_layout = layout,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(render_composer_layout_mini_preview(
                                                        layout, is_dark, tokens, selected,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .font_weight(if selected {
                                                                FontWeight::SEMIBOLD
                                                            } else {
                                                                FontWeight::MEDIUM
                                                            })
                                                            .text_color(if selected {
                                                                tokens.text
                                                            } else {
                                                                tokens.text_muted
                                                            })
                                                            .child(layout.label()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(tokens.text_faint)
                                                            .child(layout.description()),
                                                    )
                                            },
                                        )),
                                ),
                        )
                        .child(card_divider(tokens))
                        .child(setting_slider_row(
                            "Composer corner radius",
                            Some("Roundness of the floating chat box container (0–28px)."),
                            format!("{:.0}px", settings.agent_composer_radius),
                            &c.agent_composer_radius,
                            false,
                            tokens,
                        ))
                        .into_any_element()
                },
            ))
            .child(section_block(
                "Telemetry, Docks & Status Bar",
                Some("Configure the bottom status bar, context window meter, subagent dock, live activity ticker, and quick controls."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(setting_row(
                        "Status bar style",
                        Some("Keep telemetry inline in the composer, dock a full-width Console footer bar, or stay minimal."),
                        tokens,
                        segmented_control(
                            "agent-status-bar-style",
                            [
                                (
                                    "Inline",
                                    settings.agent_status_bar_style
                                        == AgentStatusBarStyle::InlineComposer,
                                ),
                                (
                                    "Docked Bar",
                                    settings.agent_status_bar_style
                                        == AgentStatusBarStyle::DockedFooter,
                                ),
                                (
                                    "Minimal",
                                    settings.agent_status_bar_style == AgentStatusBarStyle::Minimal,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentStatusBarStyle::InlineComposer,
                                    1 => AgentStatusBarStyle::DockedFooter,
                                    _ => AgentStatusBarStyle::Minimal,
                                };
                                this.mutate_settings(|s| s.agent_status_bar_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Context meter style",
                        Some("Display context window usage as a full-width progress bar, compact ring chip, both, or hidden."),
                        tokens,
                        segmented_control(
                            "agent-context-bar-style",
                            [
                                (
                                    "Progress Bar",
                                    settings.agent_context_bar_style
                                        == AgentContextBarStyle::ProgressBar,
                                ),
                                (
                                    "Ring",
                                    settings.agent_context_bar_style
                                        == AgentContextBarStyle::RingChip,
                                ),
                                (
                                    "Both",
                                    settings.agent_context_bar_style == AgentContextBarStyle::Both,
                                ),
                                (
                                    "Hidden",
                                    settings.agent_context_bar_style
                                        == AgentContextBarStyle::Hidden,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentContextBarStyle::ProgressBar,
                                    1 => AgentContextBarStyle::RingChip,
                                    2 => AgentContextBarStyle::Both,
                                    _ => AgentContextBarStyle::Hidden,
                                };
                                this.mutate_settings(
                                    |s| {
                                        s.agent_context_bar_style = st;
                                        s.agent_show_context_ring = matches!(
                                            st,
                                            AgentContextBarStyle::RingChip
                                                | AgentContextBarStyle::Both
                                        );
                                        s.agent_show_context_line = matches!(
                                            st,
                                            AgentContextBarStyle::ProgressBar
                                                | AgentContextBarStyle::Both
                                        );
                                    },
                                    cx,
                                );
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Subagent dock style",
                        Some("Show active subagents and background jobs as a multi-column tape strip, compact pills, or hidden."),
                        tokens,
                        segmented_control(
                            "agent-subagent-dock-style",
                            [
                                (
                                    "Tape Strip",
                                    settings.agent_subagent_dock_style
                                        == AgentSubagentDockStyle::TapeStrip,
                                ),
                                (
                                    "Pills",
                                    settings.agent_subagent_dock_style
                                        == AgentSubagentDockStyle::CompactPills,
                                ),
                                (
                                    "Hidden",
                                    settings.agent_subagent_dock_style
                                        == AgentSubagentDockStyle::Hidden,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentSubagentDockStyle::TapeStrip,
                                    1 => AgentSubagentDockStyle::CompactPills,
                                    _ => AgentSubagentDockStyle::Hidden,
                                };
                                this.mutate_settings(
                                    |s| {
                                        s.agent_subagent_dock_style = st;
                                        s.agent_show_live_workers =
                                            st != AgentSubagentDockStyle::Hidden;
                                    },
                                    cx,
                                );
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Live activity ticker",
                        Some("Display a subtle streaming status ticker with live tool & thinking progress."),
                        tokens,
                        Switch::new("agent-activity-ticker")
                            .checked(settings.agent_show_activity_ticker)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(
                                    |s| s.agent_show_activity_ticker = val,
                                    cx,
                                );
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Show token counters (↓ / ↑)",
                        Some("Display live input and output token counts in the Agent footer."),
                        tokens,
                        Switch::new("agent-token-counts")
                            .checked(settings.agent_show_token_counts)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_token_counts = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Show session cost ($)",
                        Some("Show estimated cumulative session cost alongside token usage."),
                        tokens,
                        Switch::new("agent-session-cost")
                            .checked(settings.agent_show_session_cost)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_session_cost = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Quick Reader/Console & Customize controls",
                        Some("Show quick Reader/Console view toggle and live Customize drawer buttons in the Agent header."),
                        tokens,
                        Switch::new("agent-view-toggle")
                            .checked(settings.agent_show_view_toggle)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_view_toggle = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .into_any_element(),
            ))
            .child(section_block(
                "Canvas & Hero",
                Some("Tune the translucent atmospheric canvas, welcome hero, and peripheral chrome inside Agent panes."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(setting_row(
                        "Atmospheric backdrop",
                        Some("Match the active app color scheme or choose a grainy mesh gradient over macOS Liquid Glass."),
                        tokens,
                        segmented_control(
                            "agent-backdrop-style",
                            [
                                (
                                    "Match Theme",
                                    settings.agent_backdrop_style == AgentBackdropStyle::ThemeMatch,
                                ),
                                (
                                    "Riot",
                                    settings.agent_backdrop_style == AgentBackdropStyle::Riot,
                                ),
                                (
                                    "Under Glow",
                                    settings.agent_backdrop_style == AgentBackdropStyle::UnderGlow,
                                ),
                                (
                                    "Minimal Glass",
                                    settings.agent_backdrop_style
                                        == AgentBackdropStyle::MinimalGlass,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentBackdropStyle::ThemeMatch,
                                    1 => AgentBackdropStyle::Riot,
                                    2 => AgentBackdropStyle::UnderGlow,
                                    _ => AgentBackdropStyle::MinimalGlass,
                                };
                                this.mutate_settings(|s| s.agent_backdrop_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Welcome hero",
                        Some("Empty-state wordmark above the composer over the atmospheric backdrop."),
                        tokens,
                        segmented_control(
                            "agent-hero-style",
                            [
                                (
                                    "Pixel Wordmark",
                                    settings.agent_hero_style == AgentHeroStyle::DotMatrixCards,
                                ),
                                (
                                    "Minimal",
                                    settings.agent_hero_style == AgentHeroStyle::EditorialMinimal,
                                ),
                                ("Blank", settings.agent_hero_style == AgentHeroStyle::Blank),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentHeroStyle::DotMatrixCards,
                                    1 => AgentHeroStyle::EditorialMinimal,
                                    _ => AgentHeroStyle::Blank,
                                };
                                this.mutate_settings(|s| s.agent_hero_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Provider badge in composer",
                        Some("Lead the active model pill with a crisp provider brand icon."),
                        tokens,
                        Switch::new("agent-provider-icon")
                            .checked(settings.agent_show_provider_icon)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_provider_icon = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Live Subagent dock",
                        Some("Dock clickable subagent & background job cards above the composer."),
                        tokens,
                        Switch::new("agent-show-workers")
                            .checked(settings.agent_show_live_workers)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_live_workers = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Right-edge prompt rail",
                        Some("Subtle turn minimap ticks along the right margin for fast navigation."),
                        tokens,
                        Switch::new("agent-prompt-rail")
                            .checked(settings.agent_show_prompt_rail)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_prompt_rail = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Context usage ring",
                        Some("Show a 16×16 circular context meter beside the Send button."),
                        tokens,
                        Switch::new("agent-context-ring")
                            .checked(settings.agent_show_context_ring)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_context_ring = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .into_any_element(),
            ))
            .child(section_block(
                "Typography, Layout & Cards",
                Some("Customize transcript typography, reading rhythm, user prompt framing, thinking blocks, and tool/diff cards."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(setting_row(
                        "Font style",
                        Some("Use Auto (follows layout preset), clean Sans prose, or full Monospace terminal reading."),
                        tokens,
                        segmented_control(
                            "agent-font-style",
                            [
                                ("Auto", settings.agent_font_style == AgentFontStyle::Auto),
                                ("Sans", settings.agent_font_style == AgentFontStyle::Sans),
                                ("Mono", settings.agent_font_style == AgentFontStyle::Mono),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentFontStyle::Auto,
                                    1 => AgentFontStyle::Sans,
                                    _ => AgentFontStyle::Mono,
                                };
                                this.mutate_settings(|s| s.agent_font_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Transcript font size",
                        Some("Base reading size for Agent messages and prompts (11.5–16.5px)."),
                        format!("{:.1}px", settings.agent_font_size),
                        &c.agent_font_size,
                        false,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Line height",
                        Some("Line spacing multiplier for Agent transcript prose (1.25–1.85×)."),
                        format!("{:.2}×", settings.agent_line_height),
                        &c.agent_line_height,
                        false,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Transcript width",
                        Some("Maximum reading measure for messages and the composer dock."),
                        tokens,
                        segmented_control(
                            "agent-transcript-width",
                            [
                                (
                                    "Focused",
                                    settings.agent_transcript_width == AgentTranscriptWidth::Focused,
                                ),
                                (
                                    "Balanced",
                                    settings.agent_transcript_width == AgentTranscriptWidth::Balanced,
                                ),
                                (
                                    "Wide",
                                    settings.agent_transcript_width == AgentTranscriptWidth::Wide,
                                ),
                                (
                                    "Full",
                                    settings.agent_transcript_width == AgentTranscriptWidth::Full,
                                ),
                            ],
                            |this, idx, cx| {
                                let w = match idx {
                                    0 => AgentTranscriptWidth::Focused,
                                    1 => AgentTranscriptWidth::Balanced,
                                    2 => AgentTranscriptWidth::Wide,
                                    _ => AgentTranscriptWidth::Full,
                                };
                                this.mutate_settings(|s| s.agent_transcript_width = w, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Message density",
                        Some("Vertical breathing room between transcript items."),
                        tokens,
                        segmented_control(
                            "agent-density",
                            [
                                ("Compact", settings.agent_density == AgentDensity::Compact),
                                (
                                    "Comfortable",
                                    settings.agent_density == AgentDensity::Comfortable,
                                ),
                                ("Spacious", settings.agent_density == AgentDensity::Spacious),
                            ],
                            |this, idx, cx| {
                                let d = match idx {
                                    0 => AgentDensity::Compact,
                                    1 => AgentDensity::Comfortable,
                                    _ => AgentDensity::Spacious,
                                };
                                this.mutate_settings(|s| s.agent_density = d, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Show heading ## markers",
                        Some("Prefix Markdown headings with subtle monospace `#` / `##` glyphs."),
                        tokens,
                        Switch::new("agent-heading-hashes")
                            .checked(settings.agent_show_heading_hashes)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_heading_hashes = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Inline Git commit SHA chips",
                        Some("Render commit hashes in responses as clickable diff-inspect chips."),
                        tokens,
                        Switch::new("agent-inline-git-chips")
                            .checked(settings.agent_show_inline_git_chips)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_inline_git_chips = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "User prompt style",
                        Some("Visual framing for your messages in the conversation stream."),
                        tokens,
                        segmented_control(
                            "agent-user-bubble",
                            [
                                (
                                    "Right Pill",
                                    settings.agent_user_bubble_style
                                        == AgentUserBubbleStyle::RightPill,
                                ),
                                (
                                    "Editorial Bar",
                                    settings.agent_user_bubble_style
                                        == AgentUserBubbleStyle::EditorialLeft,
                                ),
                                (
                                    "Minimal",
                                    settings.agent_user_bubble_style
                                        == AgentUserBubbleStyle::MinimalText,
                                ),
                                (
                                    "Console >",
                                    settings.agent_user_bubble_style
                                        == AgentUserBubbleStyle::ConsoleRule,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentUserBubbleStyle::RightPill,
                                    1 => AgentUserBubbleStyle::EditorialLeft,
                                    2 => AgentUserBubbleStyle::MinimalText,
                                    _ => AgentUserBubbleStyle::ConsoleRule,
                                };
                                this.mutate_settings(|s| s.agent_user_bubble_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Thinking display",
                        Some("Present reasoning steps as a milestone timeline, compact row, narrative, or hidden."),
                        tokens,
                        segmented_control(
                            "agent-thinking-style",
                            [
                                (
                                    "Timeline",
                                    settings.agent_thinking_style == AgentThinkingStyle::Timeline,
                                ),
                                (
                                    "Compact",
                                    settings.agent_thinking_style == AgentThinkingStyle::CompactRow,
                                ),
                                (
                                    "Narrative",
                                    settings.agent_thinking_style == AgentThinkingStyle::Narrative,
                                ),
                                (
                                    "Hidden",
                                    settings.agent_thinking_style == AgentThinkingStyle::Hidden,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentThinkingStyle::Timeline,
                                    1 => AgentThinkingStyle::CompactRow,
                                    2 => AgentThinkingStyle::Narrative,
                                    _ => AgentThinkingStyle::Hidden,
                                };
                                this.mutate_settings(|s| s.agent_thinking_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Tool block style",
                        Some("Render Grep, Read, Bash, and MCP calls as rich inline blocks, compact rows, framed cards, or minimal logs."),
                        tokens,
                        segmented_control(
                            "agent-tool-visual-style",
                            [
                                (
                                    "Rich Inline",
                                    settings.agent_tool_visual_style
                                        == AgentToolVisualStyle::RichInline,
                                ),
                                (
                                    "Compact",
                                    settings.agent_tool_visual_style
                                        == AgentToolVisualStyle::CompactRows,
                                ),
                                (
                                    "Framed",
                                    settings.agent_tool_visual_style
                                        == AgentToolVisualStyle::FramedCards,
                                ),
                                (
                                    "Minimal",
                                    settings.agent_tool_visual_style
                                        == AgentToolVisualStyle::Minimal,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentToolVisualStyle::RichInline,
                                    1 => AgentToolVisualStyle::CompactRows,
                                    2 => AgentToolVisualStyle::FramedCards,
                                    _ => AgentToolVisualStyle::Minimal,
                                };
                                this.mutate_settings(
                                    |s| {
                                        s.agent_tool_visual_style = st;
                                        match st {
                                            AgentToolVisualStyle::CompactRows => {
                                                s.agent_tool_display =
                                                    AgentToolDisplay::CompactRows;
                                            }
                                            AgentToolVisualStyle::FramedCards => {
                                                s.agent_tool_display =
                                                    AgentToolDisplay::DetailedCards;
                                            }
                                            _ => {}
                                        }
                                    },
                                    cx,
                                );
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Show tool timings",
                        Some("Display elapsed execution duration badges beside completed tool calls."),
                        tokens,
                        Switch::new("agent-tool-timings")
                            .checked(settings.agent_show_tool_timings)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_show_tool_timings = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Inline diff layout",
                        Some("Default layout for Edit / Write tool diffs inside the transcript."),
                        tokens,
                        segmented_control(
                            "agent-diff-style",
                            [
                                ("Unified", settings.agent_diff_style == AgentDiffViewStyle::Unified),
                                ("Split", settings.agent_diff_style == AgentDiffViewStyle::Split),
                                ("Compact", settings.agent_diff_style == AgentDiffViewStyle::Compact),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentDiffViewStyle::Unified,
                                    1 => AgentDiffViewStyle::Split,
                                    _ => AgentDiffViewStyle::Compact,
                                };
                                this.mutate_settings(|s| s.agent_diff_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Group consecutive file reads",
                        Some("Collapse adjacent `read` calls into a compact clickable file tree."),
                        tokens,
                        Switch::new("agent-group-reads")
                            .checked(settings.agent_group_file_reads)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_group_file_reads = val, cx);
                            }))
                            .into_any_element(),
                    ))
                    .into_any_element(),
            ))
            .into_any_element(),

        // ── TAB 3: Models, Providers & Reasoning ─────────────────────────
        AgentSettingsTab::Providers => {
            let provider_tier_card = |id: &'static str,
                                      provider_slug: &'static str,
                                      name: &'static str,
                                      subtitle: &'static str,
                                      accent: Hsla,
                                      omp_key: &'static str,
                                      cur_val: &str,
                                      opts: &[(&'static str, &'static str)],
                                      cx: &mut Context<ShellView>| {
                div()
                    .flex_1()
                    .min_w(px(230.0))
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(tokens.pane_bg.opacity(0.55))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(7.5))
                                    .bg(accent.opacity(0.16))
                                    .border_1()
                                    .border_color(accent.opacity(0.38))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(render_provider_svg(provider_slug, 15.0, accent)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(12.2))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.2))
                                            .text_color(tokens.text_muted)
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .child(omp_pill_group(
                        id, omp_key, name, cur_val, opts, omp_ok, tokens, cx,
                    ))
            };

            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .child(render_provider_onboarding_section(shell, omp_ok, tokens, cx))
                .child(render_provider_settings_matrix_section(settings, tokens))
                .child(section_block(
                    "Providers & Service Tiers",
                    Some("Manage provider service tiers, prompt cache policies, and streaming transports synced with ~/.omp/agent/config.yml."),
                    tokens,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .gap(px(10.0))
                                        .child(provider_tier_card(
                                            "tier-google",
                                            "google",
                                            "Google",
                                            "Gemini / Vertex / AI Ultra",
                                            rgb_hex(0x38BDF8),
                                            "tier.google",
                                            &omp.tier_google,
                                            &[
                                                ("none", "Default"),
                                                ("priority", "Priority"),
                                                ("flex", "Flex"),
                                            ],
                                            cx,
                                        ))
                                        .child(provider_tier_card(
                                            "tier-anthropic",
                                            "anthropic",
                                            "Anthropic",
                                            "Claude API & Subscriptions",
                                            rgb_hex(0xE89B6C),
                                            "tier.anthropic",
                                            &omp.tier_anthropic,
                                            &[
                                                ("none", "Default"),
                                                ("priority", "Priority"),
                                                ("auto", "Auto"),
                                            ],
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .gap(px(10.0))
                                        .child(provider_tier_card(
                                            "tier-openai",
                                            "openai",
                                            "OpenAI",
                                            "GPT & Codex Responses",
                                            rgb_hex(0x34D399),
                                            "tier.openai",
                                            &omp.tier_openai,
                                            &[
                                                ("auto", "Auto"),
                                                ("priority", "Priority"),
                                                ("flex", "Flex"),
                                            ],
                                            cx,
                                        ))
                                        .child(provider_tier_card(
                                            "tier-fireworks",
                                            "openrouter",
                                            "Fireworks",
                                            "Fireworks & Nexus serving lane",
                                            rgb_hex(0xFB923C),
                                            "providers.fireworksTier",
                                            &omp.providers_fireworks_tier,
                                            &[("standard", "Standard"), ("priority", "Priority")],
                                            cx,
                                        )),
                                ),
                        )
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "Prompt cache retention",
                            Some("Retention policy forwarded to providers supporting prompt caching (`providers.cacheRetention`)."),
                            tokens,
                            omp_pill_group(
                                "omp-cache-ret",
                                "providers.cacheRetention",
                                "Cache retention",
                                &omp.providers_cache_retention,
                                &[("auto", "Auto"), ("short", "Short"), ("long", "Long"), ("none", "Off")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(omp_switch_row(
                            "omp-anth-keepalive",
                            "Anthropic cache keepalive",
                            "Keep Claude's 1-hour prompt cache warm while active (`providers.anthropic.cacheKeepalive`).",
                            omp.providers_anthropic_cache_keepalive,
                            "providers.anthropic.cacheKeepalive",
                            omp_ok,
                            tokens,
                            cx,
                        ))
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "OpenAI Codex WebSockets",
                            Some("WebSocket transport policy for OpenAI Codex models (`providers.openaiWebsockets`)."),
                            tokens,
                            omp_pill_group(
                                "omp-oai-ws",
                                "providers.openaiWebsockets",
                                "OpenAI WebSockets",
                                &omp.providers_openai_websockets,
                                &[("auto", "Auto"), ("on", "On"), ("off", "Off")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(omp_switch_row(
                            "omp-delta-tunnel",
                            "Delta tunnel uploads",
                            "Upload only conversation deltas over one WebSocket per session (`providers.deltaTunnel`).",
                            omp.providers_delta_tunnel,
                            "providers.deltaTunnel",
                            omp_ok,
                            tokens,
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(section_block(
                    "Reasoning, Approvals & Model Roles",
                    Some("Default thinking intensity, approval gates, edit strategy, and role-to-model routing."),
                    tokens,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child({
                            const THINK_LEVELS: &[&str] =
                                &["off", "minimal", "low", "medium", "high", "xhigh"];
                            let cur_idx = THINK_LEVELS
                                .iter()
                                .position(|l| omp.default_thinking_level.eq_ignore_ascii_case(l))
                                .unwrap_or(4);
                            let active_lvl = THINK_LEVELS[cur_idx];
                            let (effort_fg, effort_bg) = thinking_effort_colors(active_lvl, tokens);
                            let slider_phase =
                                settings_slider_anim_phase(window, cx.reduce_motion());
                            let target_ratio = shell
                                .settings_thinking_drag_ratio
                                .unwrap_or_else(|| {
                                    cur_idx as f32 / (THINK_LEVELS.len() - 1) as f32
                                });
                            let visual_ratio = spring_f32(
                                "settings-thinking-slider-ratio",
                                target_ratio,
                                slider_spring(shell.settings_thinking_drag_ratio.is_some()),
                                window,
                                cx,
                            );
                            let bounds_measure = Rc::clone(&shell.settings_thinking_slider_bounds);
                            let bounds_click = Rc::clone(&shell.settings_thinking_slider_bounds);
                            let bounds_tracker = canvas(
                                move |bounds, _window, _cx| {
                                    let w = f32::from(bounds.size.width);
                                    if w > 1.0 {
                                        bounds_measure.set((f32::from(bounds.origin.x), w));
                                    }
                                },
                                |_bounds, _, _window, _cx| {},
                            )
                            .size_full()
                            .absolute()
                            .top_0()
                            .left_0();

                            div()
                                .py(px(6.0))
                                .flex()
                                .flex_col()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.5))
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(tokens.text)
                                                        .child("Default thinking effort"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(tokens.text_muted)
                                                        .child("Drag or click to set initial reasoning depth for new OMP sessions (`defaultThinkingLevel`)."),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .px(px(8.0))
                                                .py(px(2.5))
                                                .rounded(px(6.0))
                                                .bg(effort_bg)
                                                .border_1()
                                                .border_color(effort_fg.opacity(0.45))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.5))
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(effort_fg)
                                                .child(
                                                    Icon::new(
                                                        if active_lvl == "xhigh" {
                                                            IconName::Flame
                                                        } else {
                                                            IconName::Zap
                                                        },
                                                    )
                                                    .size(px(11.0))
                                                    .text_color(effort_fg),
                                                )
                                                .child(active_lvl),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("settings-thinking-effort-slider")
                                        .relative()
                                        .w_full()
                                        .h(px(34.0))
                                        .cursor(CursorStyle::ResizeLeftRight)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                let (ox, w) = bounds_click.get();
                                                if w > 1.0 {
                                                    let ratio = effort_slider_ratio_from_x(
                                                        f32::from(ev.position.x),
                                                        ox,
                                                        w,
                                                    );
                                                    this.settings_thinking_drag_ratio = None;
                                                    let idx = effort_index_for_ratio(
                                                        ratio,
                                                        THINK_LEVELS.len(),
                                                    );
                                                    let next = THINK_LEVELS[idx];
                                                    if omp_ok
                                                        && !this
                                                            .omp_live_config
                                                            .default_thinking_level
                                                            .eq_ignore_ascii_case(next)
                                                    {
                                                        this.set_omp_setting(
                                                            "defaultThinkingLevel",
                                                            next.to_string(),
                                                            "Default thinking",
                                                            cx,
                                                        );
                                                    } else {
                                                        cx.notify();
                                                    }
                                                }
                                            }),
                                        )
                                        .on_drag(SettingsThinkingSliderDrag, |_, _, _, cx| {
                                            cx.new(|_| EmptyView)
                                        })
                                        .on_drag_move::<SettingsThinkingSliderDrag>(cx.listener(
                                            move |this,
                                                  ev: &DragMoveEvent<SettingsThinkingSliderDrag>,
                                                  _,
                                                  cx| {
                                                let ratio = effort_slider_ratio_from_x(
                                                    f32::from(ev.event.position.x),
                                                    f32::from(ev.bounds.origin.x),
                                                    f32::from(ev.bounds.size.width),
                                                );
                                                this.settings_thinking_drag_ratio = Some(ratio);
                                                let idx = effort_index_for_ratio(
                                                    ratio,
                                                    THINK_LEVELS.len(),
                                                );
                                                let next = THINK_LEVELS[idx];
                                                if omp_ok
                                                    && !this
                                                        .omp_live_config
                                                        .default_thinking_level
                                                        .eq_ignore_ascii_case(next)
                                                {
                                                    this.set_omp_setting(
                                                        "defaultThinkingLevel",
                                                        next.to_string(),
                                                        "Default thinking",
                                                        cx,
                                                    );
                                                } else {
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .on_drop::<SettingsThinkingSliderDrag>(cx.listener(
                                            |this, _, _, cx| {
                                                this.settings_thinking_drag_ratio = None;
                                                cx.notify();
                                            },
                                        ))
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.settings_thinking_drag_ratio = None;
                                                cx.notify();
                                            }),
                                        )
                                        .on_mouse_up_out(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.settings_thinking_drag_ratio = None;
                                                cx.notify();
                                            }),
                                        )
                                        .child(bounds_tracker)
                                        .child(render_sailry_effort_track(
                                            cur_idx,
                                            THINK_LEVELS.len(),
                                            visual_ratio,
                                            shell.settings_thinking_drag_ratio.is_some(),
                                            active_lvl,
                                            slider_phase,
                                            tokens,
                                            cx.reduce_motion(),
                                        )),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .children(THINK_LEVELS.iter().enumerate().map(|(i, &lvl)| {
                                            let active = i == cur_idx;
                                            let (fg, _) = thinking_effort_colors(lvl, tokens);
                                            div()
                                                .id(SharedString::from(format!("omp-think-{lvl}")))
                                                .cursor_pointer()
                                                .px(px(4.0))
                                                .py(px(1.5))
                                                .rounded(px(4.5))
                                                .text_size(px(10.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if active {
                                                    fg
                                                } else {
                                                    tokens.text_faint
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings_thinking_drag_ratio = None;
                                                    if omp_ok {
                                                        this.set_omp_setting(
                                                            "defaultThinkingLevel",
                                                            lvl.to_string(),
                                                            "Default thinking",
                                                            cx,
                                                        );
                                                    }
                                                }))
                                                .child(lvl)
                                        })),
                                )
                        })
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "Auto-thinking max effort",
                            Some("Highest effort OMP's `auto` classifier can resolve (`providers.autoThinkingMaxEffort`)."),
                            tokens,
                            omp_pill_group(
                                "omp-auto-max",
                                "providers.autoThinkingMaxEffort",
                                "Auto max effort",
                                &omp.providers_auto_thinking_max_effort,
                                &[("high", "High"), ("xhigh", "XHigh"), ("max", "Max")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "Tool approval mode",
                            Some("Yolo runs automatically, Write prompts on mutations, Ask confirms every tool."),
                            tokens,
                            omp_pill_group(
                                "omp-approval",
                                "tools.approvalMode",
                                "Approval mode",
                                &omp.approval_mode,
                                &[("yolo", "Yolo"), ("write", "Write"), ("ask", "Ask")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "Mid-turn steering",
                            Some("How immediately-sent messages (double-Enter or ⌘Enter while busy) are delivered to OMP."),
                            tokens,
                            omp_pill_group(
                                "omp-steer",
                                "steeringMode",
                                "Steering mode",
                                &omp.steering_mode,
                                &[("all", "All"), ("one-at-a-time", "One at a time")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "Follow-up queue",
                            Some("How queued messages (single Enter while busy) drain after the active turn finishes."),
                            tokens,
                            omp_pill_group(
                                "omp-followup",
                                "followUpMode",
                                "Follow-up mode",
                                &omp.follow_up_mode,
                                &[("one-at-a-time", "One at a time"), ("all", "All")],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(setting_row(
                            "File edit strategy",
                            Some("Algorithm OMP uses to apply code edits safely."),
                            tokens,
                            omp_pill_group(
                                "omp-edit-mode",
                                "edit.mode",
                                "Edit mode",
                                &omp.edit_mode,
                                &[
                                    ("sloppy", "Sloppy"),
                                    ("hashline", "Hashline"),
                                    ("replace", "Replace"),
                                    ("patch", "Patch"),
                                ],
                                omp_ok,
                                tokens,
                                cx,
                            ),
                        ))
                        .child(card_divider(tokens))
                        .child(omp_switch_row(
                            "omp-prewalk",
                            "Plan-to-fast handoff (prewalk)",
                            "Plan todos on the active model, then switch to @smol at the first edit/write. Adds a plan nudge before stopping.",
                            omp.prewalk_enabled,
                            "prewalk.enabled",
                            omp_ok,
                            tokens,
                            cx,
                        ))
                        .when(!omp.model_roles.is_empty(), |el| {
                            el.child(
                                div()
                                    .mt(px(8.0))
                                    .p(px(11.0))
                                    .rounded(px(9.0))
                                    .bg(tokens.pane_bg.opacity(0.50))
                                    .border_1()
                                    .border_color(tokens.border_subtle)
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
                                                    .text_size(px(11.8))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(tokens.text)
                                                    .child("Configured OMP Model Roles"),
                                            )
                                            .when_some(config_path_for_open.clone(), |r, path| {
                                                r.child(
                                                    Button::new("omp-edit-config-yml")
                                                        .icon(IconName::FilePen)
                                                        .label("Edit config.yml")
                                                        .xsmall()
                                                        .outline()
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                if path.is_file() {
                                                                    this.open_file_in_viewer(
                                                                        path.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(6.0))
                                            .children(omp.model_roles.iter().map(|(role, model)| {
                                                let (pkey, pname, _, col) = infer_provider_meta(model);
                                                let has_provider = model.contains('/');
                                                let short = model.rsplit('/').next().unwrap_or(model);
                                                div()
                                                    .px(px(8.0))
                                                    .py(px(4.5))
                                                    .rounded(px(7.0))
                                                    .bg(tokens.active_bg.opacity(0.55))
                                                    .border_1()
                                                    .border_color(tokens.border_subtle)
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded(px(4.5))
                                                            .bg(col.opacity(0.18))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(render_provider_svg(
                                                                &pkey, 11.0, col,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .child(role.clone()),
                                                    )
                                                    .when(has_provider, |el| {
                                                        el.child(
                                                            div()
                                                                .text_size(px(10.0))
                                                                .text_color(tokens.text_faint)
                                                                .child(pname),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(10.2))
                                                            .text_color(tokens.text_muted)
                                                            .child(short.to_string()),
                                                    )
                                            })),
                                    ),
                            )
                        })
                        .into_any_element(),
                ))
                .into_any_element()
        }

        // ── TAB 4: OMP Compaction & Context Window ───────────────────────
        AgentSettingsTab::Compaction => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(section_block(
                "Auto-Compaction & Context Window",
                Some("Managed directly in ~/.omp/agent/config.yml — controls when OMP summarizes older turns and reserves output tokens."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(omp_switch_row(
                        "omp-compact-en",
                        "Auto-compaction",
                        "Automatically summarize older conversation history before hitting the context limit.",
                        omp.compaction_enabled,
                        "compaction.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Compaction trigger threshold",
                        Some("Context window percentage at which OMP starts auto-compacting (`compaction.thresholdPercent`)."),
                        format!("{}%", omp.compaction_threshold_percent),
                        &c.omp_compact_threshold,
                        !omp_ok || !omp.compaction_enabled,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Reserve output tokens",
                        Some("Headroom reserved for the model's response & tool calls (`compaction.reserveTokens`)."),
                        format_tokens_short(omp.compaction_reserve_tokens),
                        &c.omp_compact_reserve,
                        !omp_ok || !omp.compaction_enabled,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Keep recent history tokens",
                        Some("Recent turns kept verbatim during compaction (`compaction.keepRecentTokens`)."),
                        format_tokens_short(omp.compaction_keep_recent_tokens),
                        &c.omp_compact_keep,
                        !omp_ok || !omp.compaction_enabled,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-compact-midturn",
                        "Mid-turn compaction",
                        "Allow OMP to compact inside long multi-tool agent loops without stopping.",
                        omp.compaction_mid_turn_enabled,
                        "compaction.midTurnEnabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-compact-autocont",
                        "Auto-continue after compaction",
                        "Resume execution automatically once compaction finishes.",
                        omp.compaction_auto_continue,
                        "compaction.autoContinue",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-compact-reads",
                        "Supersede duplicate file reads",
                        "Drop stale copies of files already re-read later in the session.",
                        omp.compaction_supersede_reads,
                        "compaction.supersedeReads",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-compact-useless",
                        "Drop low-signal tool noise",
                        "Prune noisy intermediate tool outputs before summarizing.",
                        omp.compaction_drop_useless,
                        "compaction.dropUseless",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-extended-ctx",
                        "Extended context window",
                        "Enable extended 1M-token context tiers when supported by the provider.",
                        omp.extended_context,
                        "extendedContext",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .into_any_element(),
            ))
            .child(section_block(
                "Retry & Recovery",
                Some("Exponential backoff for transient API rate limits and temporary network failures."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(omp_switch_row(
                        "omp-retry-en",
                        "Auto-retry transient API errors",
                        "Retry rate limits & temporary network errors with exponential backoff.",
                        omp.retry_enabled,
                        "retry.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Max retries",
                        Some("Maximum automatic retry attempts before surfacing an error (`retry.maxRetries`)."),
                        format!("{}", omp.retry_max_retries),
                        &c.omp_retry_max,
                        !omp_ok || !omp.retry_enabled,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Retry base delay",
                        Some("Initial backoff delay before the first retry (`retry.baseDelayMs`)."),
                        format_delay_ms(omp.retry_base_delay_ms),
                        &c.omp_retry_delay_ms,
                        !omp_ok || !omp.retry_enabled,
                        tokens,
                    ))
                    .into_any_element(),
            ))
            .into_any_element(),

        // ── TAB 5: MCP Servers, LayerFS & Ephemeral Sandbox + OMP Tools ─
        AgentSettingsTab::Isolation => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(section_block(
                "MCP Servers",
                Some("Discovered, isolation, and custom MCP servers attached to OMP sessions. Also accessible via `/mcp` in any Agent pane."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(mcp_servers.is_empty(), |el| {
                        el.child(
                            div()
                                .py(px(6.0))
                                .text_size(px(12.0))
                                .text_color(tokens.text_muted)
                                .child("No MCP servers detected yet. Enable LayerFS / Sandbox MCP below or add a custom server via `/mcp`."),
                        )
                    })
                    .children(mcp_servers.iter().map(|srv| {
                        let name_toggle = srv.name.clone();
                        let name_del = srv.name.clone();
                        let is_custom = srv.source == "TermEmu settings";
                        div()
                            .id(SharedString::from(format!("settings-mcp-{}", srv.name)))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(9.0))
                            .bg(tokens.pane_bg.opacity(0.45))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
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
                                            .child(
                                                div()
                                                    .text_size(px(12.2))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .truncate()
                                                    .child(srv.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(5.5))
                                                    .py(px(1.0))
                                                    .rounded(px(4.5))
                                                    .bg(tokens.hover_bg)
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(9.8))
                                                    .text_color(tokens.text_muted)
                                                    .child(srv.transport.kind_label()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .truncate()
                                            .child(srv.source.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(is_custom, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!(
                                                "settings-mcp-rm-{}",
                                                srv.name
                                            )))
                                            .icon(IconName::Trash)
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let target = name_del.clone();
                                                this.mutate_settings(
                                                    move |s| {
                                                        s.agent_custom_mcp_servers.retain(|c| {
                                                            !c.name.eq_ignore_ascii_case(&target)
                                                        });
                                                    },
                                                    cx,
                                                );
                                                this.sync_all_agent_mcp_servers(cx);
                                            })),
                                        )
                                    })
                                    .child(
                                        Switch::new(SharedString::from(format!(
                                            "settings-mcp-sw-{}",
                                            srv.name
                                        )))
                                        .checked(srv.enabled)
                                        .on_click(cx.listener(
                                            move |this, checked: &bool, _, cx| {
                                                let enabled_v = *checked;
                                                let raw_name = name_toggle.clone();
                                                let key = raw_name.trim().to_ascii_lowercase();
                                                this.mutate_settings(
                                                    move |s| {
                                                        for custom in &mut s.agent_custom_mcp_servers
                                                        {
                                                            if custom
                                                                .name
                                                                .eq_ignore_ascii_case(&raw_name)
                                                            {
                                                                custom.enabled = enabled_v;
                                                            }
                                                        }
                                                        s.agent_disabled_mcp_servers.retain(|d| {
                                                            d.trim().to_ascii_lowercase() != key
                                                        });
                                                        s.agent_enabled_mcp_servers.retain(|e| {
                                                            e.trim().to_ascii_lowercase() != key
                                                        });
                                                        if enabled_v {
                                                            s.agent_enabled_mcp_servers.push(key);
                                                        } else {
                                                            s.agent_disabled_mcp_servers.push(key);
                                                        }
                                                    },
                                                    cx,
                                                );
                                                this.sync_all_agent_mcp_servers(cx);
                                            },
                                        )),
                                    ),
                            )
                    }))
                    .into_any_element(),
            ))
            .child(section_block(
                "Permissions & Sandbox",
                Some("Control Agent tool approvals, filesystem write boundaries, and network access. Also accessible from the chat pane footer or `/sandbox`."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(setting_row(
                        "Permissions",
                        Some(settings.agent_permission_mode.description()),
                        tokens,
                        segmented_control(
                            "agent-perm-mode",
                            [
                                (
                                    "Supervised",
                                    settings.agent_permission_mode
                                        == AgentPermissionMode::Supervised,
                                ),
                                (
                                    "Auto-accept edits",
                                    settings.agent_permission_mode
                                        == AgentPermissionMode::AutoAcceptEdits,
                                ),
                                (
                                    "Auto",
                                    settings.agent_permission_mode == AgentPermissionMode::Auto,
                                ),
                                (
                                    "Full access",
                                    settings.agent_permission_mode
                                        == AgentPermissionMode::FullAccess,
                                ),
                            ],
                            |this, idx, cx| {
                                let mode = match idx {
                                    0 => AgentPermissionMode::Supervised,
                                    1 => AgentPermissionMode::AutoAcceptEdits,
                                    2 => AgentPermissionMode::Auto,
                                    _ => AgentPermissionMode::FullAccess,
                                };
                                this.mutate_settings(|s| s.agent_permission_mode = mode, cx);
                                this.sync_agent_sandbox_policies(cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Sandbox",
                        Some(settings.agent_sandbox_mode.description()),
                        tokens,
                        segmented_control(
                            "agent-sb-mode",
                            [
                                ("Off", settings.agent_sandbox_mode == AgentSandboxMode::Off),
                                (
                                    "Workspace write",
                                    settings.agent_sandbox_mode
                                        == AgentSandboxMode::WorkspaceWrite,
                                ),
                                (
                                    "Read-only",
                                    settings.agent_sandbox_mode == AgentSandboxMode::ReadOnly,
                                ),
                            ],
                            |this, idx, cx| {
                                let mode = match idx {
                                    0 => AgentSandboxMode::Off,
                                    1 => AgentSandboxMode::WorkspaceWrite,
                                    _ => AgentSandboxMode::ReadOnly,
                                };
                                this.mutate_settings(|s| s.agent_sandbox_mode = mode, cx);
                                this.sync_agent_sandbox_policies(cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Network access",
                        Some("Package registries, the agent's API and the hosts you allow."),
                        tokens,
                        Switch::new("agent-sb-net")
                            .checked(settings.agent_sandbox_network_access)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                let next = *checked;
                                this.mutate_settings(
                                    |s| s.agent_sandbox_network_access = next,
                                    cx,
                                );
                                this.sync_agent_sandbox_policies(cx);
                            }))
                            .into_any_element(),
                    ))
                    .into_any_element(),
            ))
            .child(section_block(
                "Workspace Isolation — LayerFS & Ephemeral Sandbox",
                Some("Run OMP sessions on copy-on-write branched host mounts with Ephemeral-AI-Lab/layerfs and isolated sandboxes via Ephemeral-AI-Lab/ephemeral-sandbox. Also accessible via `/layerfs`."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(setting_row(
                        "Default workspace isolation",
                        Some(settings.agent_isolation_mode.description()),
                        tokens,
                        segmented_control(
                            "agent-iso-mode",
                            [
                                (
                                    "Automatic",
                                    settings.agent_isolation_mode == AgentIsolationMode::Auto,
                                ),
                                (
                                    "Direct",
                                    settings.agent_isolation_mode
                                        == AgentIsolationMode::DirectCheckout,
                                ),
                                (
                                    "LayerFS",
                                    settings.agent_isolation_mode
                                        == AgentIsolationMode::LayerFsHost,
                                ),
                                (
                                    "Sandbox",
                                    settings.agent_isolation_mode
                                        == AgentIsolationMode::EphemeralSandbox,
                                ),
                            ],
                            |this, idx, cx| {
                                let mode = match idx {
                                    0 => AgentIsolationMode::Auto,
                                    1 => AgentIsolationMode::DirectCheckout,
                                    2 => AgentIsolationMode::LayerFsHost,
                                    _ => AgentIsolationMode::EphemeralSandbox,
                                };
                                this.mutate_settings(|s| s.agent_isolation_mode = mode, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "LayerFS store namespace",
                        Some("Store prefix used when forking & mounting isolated LayerFS agent branches."),
                        tokens,
                        div()
                            .w(px(190.0))
                            .child(Input::new(&c.agent_layerfs_store_input))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Auto-attach @layerfs/mcp",
                        Some("Expose LayerFS branch, snapshot, mount, diff & publish tools to OMP via MCP."),
                        tokens,
                        Switch::new("iso-layerfs-mcp")
                            .checked(settings.agent_attach_layerfs_mcp)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_attach_layerfs_mcp = val, cx);
                                this.sync_all_agent_mcp_servers(cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "LayerFS Admin MCP profile",
                        Some("Include store management, garbage collection & branch publish tools in @layerfs/mcp."),
                        tokens,
                        Switch::new("iso-layerfs-admin")
                            .checked(settings.agent_layerfs_mcp_admin)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_layerfs_mcp_admin = val, cx);
                                this.sync_all_agent_mcp_servers(cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Ephemeral Sandbox · Management MCP",
                        Some("Attach `sandbox-mcp --set management` (create, clone, destroy sandboxes)."),
                        tokens,
                        Switch::new("iso-sbx-mgmt")
                            .checked(settings.agent_attach_sandbox_mgmt_mcp)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(
                                    |s| s.agent_attach_sandbox_mgmt_mcp = val,
                                    cx,
                                );
                                this.sync_all_agent_mcp_servers(cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Ephemeral Sandbox · Runtime MCP",
                        Some("Attach `sandbox-mcp --set runtime` (exec commands & file ops inside sandbox)."),
                        tokens,
                        Switch::new("iso-sbx-runtime")
                            .checked(settings.agent_attach_sandbox_runtime_mcp)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(
                                    |s| s.agent_attach_sandbox_runtime_mcp = val,
                                    cx,
                                );
                                this.sync_all_agent_mcp_servers(cx);
                            }))
                            .into_any_element(),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Ephemeral Sandbox · Observability MCP",
                        Some("Attach `sandbox-mcp --set observability` (logs, health & metrics)."),
                        tokens,
                        Switch::new("iso-sbx-obs")
                            .checked(settings.agent_attach_sandbox_obs_mcp)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let val = *v;
                                this.mutate_settings(|s| s.agent_attach_sandbox_obs_mcp = val, cx);
                                this.sync_all_agent_mcp_servers(cx);
                            }))
                            .into_any_element(),
                    ))
                    // Local installation status cards + 1-click Terminal install buttons
                    .child(
                        div()
                            .mt(px(4.0))
                            .p(px(11.0))
                            .rounded(px(9.0))
                            .bg(tokens.pane_bg.opacity(0.50))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.5))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .child("Ephemeral-AI-Lab/layerfs"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_muted)
                                                    .child(if infra.layerfs_fully_ready() {
                                                        "CLI + daemon installed · LayerFS home ready (runs automatically)"
                                                    } else if infra.layerfs_binary.is_some()
                                                        && infra.layerfs_daemon_binary.is_none()
                                                    {
                                                        "layerfs-daemon missing — click Install to build both binaries"
                                                    } else if infra.layerfs_binary.is_some() {
                                                        "CLI + daemon installed · home initializes automatically on Agent open"
                                                    } else {
                                                        "Not installed locally — click Install to build layerfs + layerfs-daemon"
                                                    }),
                                            ),
                                    )
                                    .child(if infra.layerfs_fully_ready() {
                                        div()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(kt.success.opacity(0.14))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(kt.success)
                                            .child("Ready")
                                            .into_any_element()
                                    } else {
                                        Button::new("settings-install-layerfs")
                                            .label(if infra.layerfs_binary.is_some() {
                                                "Complete Setup"
                                            } else {
                                                "Install LayerFS"
                                            })
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_command_in_terminal(
                                                    LAYERFS_INSTALL_CMD.to_string(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .into_any_element()
                                    }),
                            )
                            .child(card_divider(tokens))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.5))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .child("Ephemeral-AI-Lab/ephemeral-sandbox"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_muted)
                                                    .child(if infra.sandbox_gateway_running {
                                                        "Gateway running on 127.0.0.1:7878 · sandbox CLIs ready"
                                                    } else if infra.sandbox_installed() {
                                                        if infra.docker_running {
                                                            "Installed · gateway starts automatically on Agent open"
                                                        } else {
                                                            "Installed · start Docker Desktop so gateway can auto-start"
                                                        }
                                                    } else {
                                                        "Not installed locally — click Install to download macOS arm64 binaries"
                                                    }),
                                            ),
                                    )
                                    .child(if infra.sandbox_gateway_running {
                                        div()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(kt.success.opacity(0.14))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(kt.success)
                                            .child("Running")
                                            .into_any_element()
                                    } else if infra.sandbox_installed() {
                                        div()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(kt.warning.opacity(0.16))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(kt.warning)
                                            .child(if infra.docker_running {
                                                "Ready"
                                            } else {
                                                "Needs Docker"
                                            })
                                            .into_any_element()
                                    } else {
                                        Button::new("settings-install-sandbox")
                                            .label("Install Sandbox")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_command_in_terminal(
                                                    EPHEMERAL_SANDBOX_INSTALL_CMD.to_string(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .into_any_element()
                                    }),
                            ),
                    )
                    .into_any_element(),
            ))
            .child(section_block(
                "OMP Tools, LSP, Memory & Subagents",
                Some("Enable or disable OMP's native tool suite, language server diagnostics, persistent memory, and parallel subagents."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(omp_switch_row(
                        "omp-lsp",
                        "Language Server Protocol (LSP)",
                        "Expose diagnostics, hover, go-to-definition, and symbol search to OMP.",
                        omp.lsp_enabled,
                        "lsp.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-lsp-diag",
                        "LSP diagnostics on write",
                        "Automatically return compiler/type errors right after file edits.",
                        omp.lsp_diagnostics_on_write,
                        "lsp.diagnosticsOnWrite",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-plan",
                        "Plan Mode",
                        "Allow OMP to draft and request interactive approval on implementation plans.",
                        omp.plan_enabled,
                        "plan.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-todo",
                        "Todo Progress Tracker",
                        "Enable the todo tool and sync live task checklists to the Agent composer.",
                        omp.todo_enabled,
                        "todo.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-todo-reminders",
                        "Todo stop reminders",
                        "Remind the agent about open todos before stopping and mid-run (`todo.reminders`). Turn off to stop extra follow-up nudges.",
                        omp.todo_reminders,
                        "todo.reminders",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-web",
                        "Web Search & Fetch",
                        "Allow OMP to search the web and cite live documentation.",
                        omp.web_search_enabled,
                        "web_search.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-ast-edit",
                        "Structural AST Edit",
                        "Enable syntax-tree aware code transformations.",
                        omp.ast_edit_enabled,
                        "astEdit.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-browser",
                        "Browser automation",
                        "Allow OMP to inspect pages and drive headless browser checks.",
                        omp.browser_enabled,
                        "browser.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-checkpoint",
                        "Checkpoints & Rewind",
                        "Allow saving and rewinding filesystem checkpoints mid-session.",
                        omp.checkpoint_enabled,
                        "checkpoint.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Memory backend",
                        Some("Persistent cross-session memory storage for retain & recall."),
                        tokens,
                        omp_pill_group(
                            "omp-mem",
                            "memory.backend",
                            "Memory backend",
                            &omp.memory_backend,
                            &[("off", "Off"), ("local", "Local"), ("cloud", "Cloud")],
                            omp_ok,
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_slider_row(
                        "Subagent concurrency",
                        Some("Maximum parallel OMP subagent workers (`task.maxConcurrency`)."),
                        format!("{}", omp.task_max_concurrency),
                        &c.omp_task_concurrency,
                        !omp_ok,
                        tokens,
                    ))
                    .child(card_divider(tokens))
                    .child(omp_switch_row(
                        "omp-task-iso",
                        "Isolate subagent worktrees",
                        "Run parallel editing subagents in isolated worktrees to avoid merge clashes.",
                        omp.task_isolation_enabled,
                        "task.isolation.enabled",
                        omp_ok,
                        tokens,
                        cx,
                    ))
                    .into_any_element(),
            ))
            .into_any_element(),

        // ── TAB 6: Complete Dynamic OMP Config Browser (all 727 settings) ─
        AgentSettingsTab::AllOmp => render_all_omp_tab(shell, omp_ok, tokens, cx),
    };

    let subtab_fade = sample_enter(
        SharedString::from(format!("agent-subtab-page-{}", active_tab.label())),
        155,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(tab_bar)
        // Live save status banner when syncing OMP config.yml
        .when_some(shell.omp_config_status.clone(), |el, (msg, is_err)| {
            el.child(
                div()
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(9.0))
                    .bg(if is_err {
                        kt.danger.opacity(0.14)
                    } else {
                        kt.success.opacity(0.12)
                    })
                    .border_1()
                    .border_color(if is_err {
                        kt.danger.opacity(0.35)
                    } else {
                        kt.success.opacity(0.30)
                    })
                    .text_size(px(11.5))
                    .text_color(if is_err { kt.danger } else { tokens.text })
                    .child(msg),
            )
        })
        .child(
            div()
                .w_full()
                .pt(px((1.0 - subtab_fade) * 4.0))
                .opacity(subtab_fade)
                .child(tab_body),
        )
        .into_any_element()
}

fn render_files_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let c = &shell.settings_controls;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .child(section_block(
            "File Explorer",
            Some("Toggle the Files side panel in any layout with ⌃⌘E."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Show hidden files",
                    Some("Include dotfiles and dot-directories in the explorer tree."),
                    tokens,
                    Switch::new("toggle-hidden-files")
                        .checked(settings.show_hidden_files)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.show_hidden_files = v, cx);
                            this.refresh_files_panel(cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Auto-hide Files on open",
                    Some("Collapse the file tree automatically after opening a file into a pane."),
                    tokens,
                    Switch::new("toggle-autohide-files")
                        .checked(settings.files_auto_hide_on_open)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.files_auto_hide_on_open = v, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Code Editor",
            Some("Preferences for editable source panes opened from Files or ⌘-clicked paths."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(render_editor_keymap_selector("files-editor-km", settings, tokens, cx))
                .child(setting_row(
                    "Line numbers",
                    Some("Display line gutters inside the code editor."),
                    tokens,
                    Switch::new("toggle-line-nums")
                        .checked(settings.viewer_line_numbers)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.viewer_line_numbers = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(slider_row(
                    "Editor font size",
                    format!("{:.1} px", settings.viewer_font_size),
                    &c.viewer_font_size,
                    tokens,
                ))
                .child(setting_row(
                    "Tab size",
                    None,
                    tokens,
                    segmented_control(
                        "set-tab-size",
                        [
                            ("2", settings.editor_tab_size == 2),
                            ("4", settings.editor_tab_size == 4),
                            ("8", settings.editor_tab_size == 8),
                        ],
                        |this, idx, cx| {
                            let sz = match idx {
                                0 => 2,
                                1 => 4,
                                _ => 8,
                            };
                            this.mutate_settings(|s| s.editor_tab_size = sz, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
                .child(setting_row(
                    "Insert spaces",
                    Some("Use spaces instead of tab characters when indenting."),
                    tokens,
                    Switch::new("toggle-insert-spaces")
                        .checked(settings.editor_insert_spaces)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.editor_insert_spaces = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Word wrap",
                    Some("Soft-wrap long lines inside new code editor panes."),
                    tokens,
                    Switch::new("toggle-word-wrap")
                        .checked(settings.editor_word_wrap)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.editor_word_wrap = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Trim trailing whitespace on save",
                    Some("Remove trailing spaces from every line when saving with ⌘S."),
                    tokens,
                    Switch::new("toggle-editor-trim")
                        .checked(settings.editor_trim_trailing_whitespace)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.editor_trim_trailing_whitespace = v, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Insert final newline on save",
                    Some("Ensure saved files end with a trailing newline character."),
                    tokens,
                    Switch::new("toggle-editor-eof")
                        .checked(settings.editor_insert_final_newline)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.editor_insert_final_newline = v, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_notifications_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let ncfg = &settings.notifications;
    let kt = cx.theme().clone();
    let active_bg = tokens.active_bg;
    let hover_bg = tokens.hover_bg;
    let accent = tokens.accent;
    let home = dirs::home_dir();
    let shorten_path = |p: &std::path::Path| -> String {
        if let Some(h) = &home
            && let Ok(rel) = p.strip_prefix(h)
        {
            return format!("~/{}", rel.display());
        }
        p.display().to_string()
    };

    let cli_example = format!(
        "{} notify --agent custom --kind needs-input --title \"Agent ready\" --body \"Waiting for review\"",
        resolve_notify_binary_path().display()
    );
    let cli_for_copy = cli_example.clone();
    let current_sound = ncfg.sound.clone();
    let preview_sound = current_sound.clone();

    let hook_rows: Vec<AnyElement> = shell
        .agent_hook_statuses
        .iter()
        .map(|status| {
            let kind = status.kind;
            let installed = status.installed;
            let detected = status.detected;
            let cfg_path = shorten_path(&status.config_path);
            let (badge_lbl, badge_color) = if installed {
                ("Connected", kt.success)
            } else if detected {
                ("Detected", tokens.accent)
            } else {
                ("Not detected", tokens.text_faint)
            };

            div()
                .id(SharedString::from(format!("hook-row-{}", kind.name())))
                .w_full()
                .py(px(9.0))
                .border_t_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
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
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(kind.name()),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .h(px(18.0))
                                        .rounded_full()
                                        .bg(badge_color.opacity(0.14))
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_color)
                                        .child(badge_lbl),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(format!("{} · {}", kind.events_summary(), cfg_path)),
                        ),
                )
                .child(
                    if installed {
                        Button::new(SharedString::from(format!("hook-btn-{}", kind.name())))
                            .ghost()
                            .xsmall()
                            .label("Disconnect")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_agent_hook(kind, cx);
                            }))
                    } else if detected {
                        Button::new(SharedString::from(format!("hook-btn-{}", kind.name())))
                            .primary()
                            .xsmall()
                            .icon(IconName::Plug)
                            .label("Connect")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_agent_hook(kind, cx);
                            }))
                    } else {
                        Button::new(SharedString::from(format!("hook-btn-{}", kind.name())))
                            .outline()
                            .xsmall()
                            .label("Install hook")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_agent_hook(kind, cx);
                            }))
                    }
                    .into_any_element(),
                )
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(section_block(
            "Agent notification hooks",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                // Always-on built-in terminal OSC/BEL protocol row
                .child(
                    div()
                        .w_full()
                        .pb(px(9.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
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
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child("Built-in Terminal Protocols"),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .h(px(18.0))
                                                .rounded_full()
                                                .bg(kt.success.opacity(0.14))
                                                .flex()
                                                .items_center()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(kt.success)
                                                .child("Always active"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_muted)
                                        .child("Terminal protocols (OSC & BEL)"),
                                ),
                        )
                        .child(
                            Button::new("notif-send-test-btn")
                                .outline()
                                .xsmall()
                                .icon(IconName::BellRing)
                                .label("Send test")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.send_test_agent_notification(window, cx);
                                })),
                        ),
                )
                .children(hook_rows)
                // Custom script / CLI bridge snippet
                .child(
                    div()
                        .mt(px(8.0))
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text_muted)
                                        .child("Custom agent or script CLI bridge"),
                                )
                                .child(
                                    Button::new("notif-copy-cli-btn")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Copy)
                                        .label("Copy command")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(
                                                gpui_kit::ClipboardItem::new_string(
                                                    cli_for_copy.clone(),
                                                ),
                                            );
                                            this.show_toast("Copied notify CLI command".into(), cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .p(px(9.0))
                                .rounded(px(7.0))
                                .bg(tokens.hover_bg.opacity(0.65))
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(tokens.text_muted)
                                .child(cli_example),
                        ),
                )
                .into_any_element(),
        ))
        .child(section_block(
            "Delivery & sounds",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Enable agent notifications",
                    Some("Receive alerts from hooks, OSC sequences, and background panes."),
                    tokens,
                    Switch::new("sw-notif-enabled")
                        .checked(ncfg.enabled)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.enabled = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Do Not Disturb",
                    Some("Silence sounds, toasts, and macOS banners while keeping unread counts."),
                    tokens,
                    Switch::new("sw-notif-dnd")
                        .checked(ncfg.do_not_disturb)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.do_not_disturb = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Floating in-app toasts",
                    Some("Show clickable glass alert cards in the top-right corner."),
                    tokens,
                    Switch::new("sw-notif-toasts")
                        .checked(ncfg.in_app_toasts)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.in_app_toasts = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Keep \"Needs input\" toasts pinned",
                    Some("Hold permission and question alerts until you click or dismiss them."),
                    tokens,
                    Switch::new("sw-notif-sticky")
                        .checked(ncfg.sticky_needs_input)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.sticky_needs_input = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Native macOS desktop banners",
                    Some("Deliver to macOS Notification Center when TermEmu is in the background."),
                    tokens,
                    Switch::new("sw-notif-os")
                        .checked(ncfg.desktop_notifications)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.desktop_notifications = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Show macOS banners even when focused",
                    Some("Also mirror alerts to macOS Notification Center while using TermEmu."),
                    tokens,
                    Switch::new("sw-notif-os-focused")
                        .checked(ncfg.desktop_when_focused)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.desktop_when_focused = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Suppress alerts for the active pane",
                    Some("Skip toasts and sounds when you are already viewing that focused pane."),
                    tokens,
                    Switch::new("sw-notif-suppress")
                        .checked(ncfg.suppress_focused_pane)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.suppress_focused_pane = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Promote terminal bell (BEL) to alert",
                    Some("Turn BEL signals from background or agent panes into clickable alerts."),
                    tokens,
                    Switch::new("sw-notif-bell")
                        .checked(ncfg.promote_agent_bell)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.notifications.promote_agent_bell = val, cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_row(
                    "Notify when background pane exits",
                    Some("Alert when a process in an unfocused tab or split finishes or fails."),
                    tokens,
                    Switch::new("sw-notif-exit")
                        .checked(ncfg.notify_on_background_exit)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(
                                |s| s.notifications.notify_on_background_exit = val,
                                cx,
                            );
                        }))
                        .into_any_element(),
                ))
                // Sound picker row
                .child(
                    div()
                        .w_full()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(tokens.border_subtle)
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
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child("Alert sound"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(tokens.text_muted)
                                                .child("Native macOS system chime played for incoming alerts."),
                                        ),
                                )
                                .child(
                                    Button::new("notif-sound-preview")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .label("Preview")
                                        .disabled(preview_sound.eq_ignore_ascii_case("off"))
                                        .on_click(move |_, _, _| {
                                            play_notification_sound(&preview_sound);
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(NOTIFICATION_SOUNDS.iter().map(|&snd| {
                                    let selected = current_sound.eq_ignore_ascii_case(snd);
                                    div()
                                        .id(SharedString::from(format!("notif-snd-{snd}")))
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .rounded(px(6.5))
                                        .when(selected, |d| {
                                            d.bg(active_bg)
                                                .border_1()
                                                .border_color(accent.opacity(0.55))
                                        })
                                        .when(!selected, |d| {
                                            d.border_1()
                                                .border_color(tokens.border_subtle)
                                                .hover(move |s| s.bg(hover_bg))
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .font_weight(if selected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if selected {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(
                                                |s| s.notifications.sound = snd.to_string(),
                                                cx,
                                            );
                                            play_notification_sound(snd);
                                        }))
                                        .child(snd)
                                })),
                        ),
                )
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_keyboard_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let kt = cx.theme().clone();
    let query = shell.shortcut_search_query.trim().to_lowercase();
    let recording_id = shell.recording_shortcut_id;
    let overrides = &settings.keybinding_overrides;

    // Detect duplicate bindings within the same key context.
    let mut binding_counts: HashMap<(Option<&'static str>, String), usize> = HashMap::new();
    for def in SHORTCUT_DEFS {
        let eff = effective_binding(def, overrides).trim().to_ascii_lowercase();
        if !eff.is_empty() {
            *binding_counts.entry((def.context, eff)).or_insert(0) += 1;
        }
    }

    let hover_bg = tokens.hover_bg;
    let accent = tokens.accent;

    let mut group_order: Vec<&'static str> = Vec::new();
    let mut grouped: HashMap<&'static str, Vec<&'static crate::actions::ShortcutDef>> =
        HashMap::new();
    for def in SHORTCUT_DEFS {
        let eff = effective_binding(def, overrides);
        let disp = format_keystroke_display(eff).to_lowercase();
        let matches = query.is_empty()
            || def.label.to_lowercase().contains(&query)
            || def.group.to_lowercase().contains(&query)
            || eff.to_lowercase().contains(&query)
            || disp.contains(&query);
        if !matches {
            continue;
        }
        if !grouped.contains_key(def.group) {
            group_order.push(def.group);
        }
        grouped.entry(def.group).or_default().push(def);
    }

    let group_cards: Vec<AnyElement> = group_order
        .into_iter()
        .filter_map(|group_name| {
            let defs = grouped.remove(group_name)?;
            let rows: Vec<AnyElement> = defs
                .into_iter()
                .enumerate()
                .map(|(i, def)| {
                    let eff = effective_binding(def, overrides);
                    let is_recording = recording_id == Some(def.id);
                    let is_modified = overrides.contains_key(def.id);
                    let is_unbound = eff.trim().is_empty();
                    let is_conflict = !is_unbound
                        && binding_counts
                            .get(&(def.context, eff.trim().to_ascii_lowercase()))
                            .copied()
                            .unwrap_or(0)
                            > 1;
                    let display = format_keystroke_display(eff);
                    let def_id = def.id;

                    div()
                        .id(SharedString::from(format!("kb-row-{}", def.id)))
                        .w_full()
                        .min_h(px(38.0))
                        .py(px(5.0))
                        .when(i > 0, |d| d.border_t_1().border_color(tokens.border_subtle))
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
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(tokens.text)
                                        .truncate()
                                        .child(def.label),
                                )
                                .when(is_modified, |d| {
                                    d.child(
                                        div()
                                            .px(px(5.5))
                                            .h(px(16.0))
                                            .rounded_full()
                                            .bg(accent.opacity(0.16))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(accent)
                                            .child("Edited"),
                                    )
                                })
                                .when(is_conflict, |d| {
                                    d.child(
                                        div()
                                            .px(px(5.5))
                                            .h(px(16.0))
                                            .rounded_full()
                                            .bg(kt.warning.opacity(0.18))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(kt.warning)
                                            .child("Conflict"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("kb-bind-{}", def.id)))
                                        .h(px(26.0))
                                        .min_w(px(70.0))
                                        .px(px(9.0))
                                        .rounded(px(6.5))
                                        .border_1()
                                        .border_color(if is_recording {
                                            accent
                                        } else if is_conflict {
                                            kt.warning.opacity(0.75)
                                        } else {
                                            tokens.border_strong
                                        })
                                        .bg(if is_recording {
                                            accent.opacity(0.18)
                                        } else {
                                            tokens.pane_bg.opacity(0.65)
                                        })
                                        .when(!is_recording, |d| d.hover(move |s| s.bg(hover_bg)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(tokens.ui_sans.clone())
                                        .text_size(px(11.5))
                                        .line_height(px(14.0))
                                        .font_weight(if is_recording {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if is_recording {
                                            accent
                                        } else if is_unbound {
                                            tokens.text_faint
                                        } else {
                                            tokens.text
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.start_recording_shortcut(def_id, window, cx);
                                        }))
                                        .child(if is_recording {
                                            "Press keys…".to_string()
                                        } else {
                                            display
                                        }),
                                )
                                .when(is_modified, |d| {
                                    d.child(
                                        Button::new(SharedString::from(format!(
                                            "kb-reset-{}",
                                            def.id
                                        )))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::RotateCcw)
                                        .tooltip("Reset to default shortcut")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reset_shortcut_override(def_id, cx);
                                        })),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect();

            Some(section_block(
                group_name,
                None,
                tokens,
                div().w_full().flex().flex_col().children(rows).into_any_element(),
            ))
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(section_block(
            "Code Editor Keybindings",
            Some("Switch the built-in code editor between Direct Edit, Vim, Emacs, Helix, and Nano bindings live."),
            tokens,
            render_editor_keymap_selector("kb-editor-km", settings, tokens, cx),
        ))
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(11.0))
                .bg(tokens.hover_bg.opacity(0.24))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div().flex_1().child(
                                Input::new(&shell.settings_controls.shortcut_search_input)
                                    .small()
                                    .cleanable(true)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(12.5))
                                            .text_color(tokens.text_faint),
                                    ),
                            ),
                        )
                        .when(!overrides.is_empty(), |d| {
                            d.child(
                                Button::new("kb-reset-all")
                                    .outline()
                                    .xsmall()
                                    .icon(IconName::RotateCcw)
                                    .label("Reset all")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_all_shortcuts(cx);
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if recording_id.is_some() {
                            accent
                        } else {
                            tokens.text_muted
                        })
                        .child(if recording_id.is_some() {
                            "Listening — press your new key combination now (Esc cancels · Backspace unbinds)."
                        } else {
                            "Click any keycap to record a custom shortcut. Changes apply live immediately and sync to ⌘K."
                        }),
                ),
        )
        .children(group_cards)
        .into_any_element()
}

fn render_editor_keymap_selector(
    id_prefix: &'static str,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let active = settings.editor_keymap;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(EditorKeymap::ALL.iter().copied().map(|km| {
                    let selected = active == km;
                    pill_button(
                        SharedString::from(format!("{id_prefix}-{}", km.short_label())),
                        km.label(),
                        selected,
                        tokens,
                        cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(|s| s.editor_keymap = km, cx);
                            this.show_toast(format!("Editor bindings: {}", km.label()), cx);
                        }),
                    )
                })),
        )
        .child(
            div()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(tokens.hover_bg.opacity(0.32))
                .border_1()
                .border_color(tokens.border_subtle)
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_muted)
                .child(active.description()),
        )
        .into_any_element()
}

fn render_sessions_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let path_str = default_settings_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Unavailable".to_string());
    let kt = cx.theme().clone();
    let (status_text, status_color) = match &shell.update_state {
        UpdateState::Idle => (
            format!("Version v{} · Syncs from GitHub Releases", term_core::CURRENT_VERSION),
            tokens.text_faint,
        ),
        UpdateState::Checking => ("Checking GitHub Releases…".to_string(), tokens.text_muted),
        UpdateState::UpToDate => (
            format!("TermEmu v{} is up to date", term_core::CURRENT_VERSION),
            kt.success,
        ),
        UpdateState::Available(rel) => (
            format!("Update v{} is ready to download ({})", rel.version, rel.asset_name),
            tokens.accent,
        ),
        UpdateState::Installing(ver) => (
            format!("Downloading & installing v{ver} into /Applications…"),
            tokens.text_muted,
        ),
        UpdateState::ReadyToRelaunch { version, .. } => (
            format!("v{version} installed in /Applications/TermEmu.app · Relaunch to finish"),
            kt.success,
        ),
        UpdateState::Failed(msg) => (msg.clone(), kt.danger),
    };

    let release_url = match &shell.update_state {
        UpdateState::Available(rel) => Some(rel.html_url.clone()),
        _ => None,
    };

    let update_action_btn: AnyElement = match &shell.update_state {
        UpdateState::Checking => Button::new("updates-checking")
            .outline()
            .xsmall()
            .disabled(true)
            .label("Checking…")
            .into_any_element(),
        UpdateState::Installing(ver) => Button::new("updates-installing")
            .outline()
            .xsmall()
            .disabled(true)
            .label(format!("Installing v{ver}…"))
            .into_any_element(),
        UpdateState::Available(rel) => Button::new("updates-install")
            .primary()
            .xsmall()
            .icon(IconName::Download)
            .label(format!("Install v{}", rel.version))
            .on_click(cx.listener(|this, _, _, cx| {
                this.install_available_update(cx);
            }))
            .into_any_element(),
        UpdateState::ReadyToRelaunch { .. } => Button::new("updates-relaunch")
            .primary()
            .xsmall()
            .icon(IconName::RefreshCw)
            .label("Relaunch TermEmu")
            .on_click(cx.listener(|this, _, _, cx| {
                this.relaunch_installed_update(cx);
            }))
            .into_any_element(),
        _ => Button::new("updates-check-now")
            .outline()
            .xsmall()
            .icon(IconName::RefreshCw)
            .label("Check for updates")
            .on_click(cx.listener(|this, _, _, cx| {
                this.check_for_updates(true, cx);
            }))
            .into_any_element(),
    };

    let home_dir = dirs::home_dir();
    let short_dir = |p: &std::path::Path| -> String {
        if let Some(h) = &home_dir
            && let Ok(rel) = p.strip_prefix(h)
        {
            let s = rel.display().to_string();
            return if s.is_empty() {
                "~".to_string()
            } else {
                format!("~/{s}")
            };
        }
        p.display().to_string()
    };

    let workspace_rows: Vec<AnyElement> = shell
        .workspace
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let tid = tab.id;
            let is_active = tid == shell.workspace.active_tab_id;
            let cwd_label = short_dir(&tab.focused_cwd());
            let group_label = tab.group.clone();
            div()
                .id(SharedString::from(format!("sess-tab-row-{}", tid.0)))
                .w_full()
                .py(px(8.0))
                .when(i > 0, |d| d.border_t_1().border_color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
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
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .truncate()
                                        .child(tab.display_title()),
                                )
                                .when_some(group_label, |d, g| {
                                    d.child(
                                        div()
                                            .px(px(6.0))
                                            .h(px(17.0))
                                            .rounded_full()
                                            .bg(tokens.accent.opacity(0.15))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.accent)
                                            .child(g),
                                    )
                                })
                                .when(is_active, |d| {
                                    d.child(
                                        div()
                                            .px(px(5.5))
                                            .h(px(16.0))
                                            .rounded_full()
                                            .bg(tokens.hover_bg)
                                            .flex()
                                            .items_center()
                                            .text_size(px(9.5))
                                            .text_color(tokens.text_faint)
                                            .child("Active"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(cwd_label),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("sess-mv-{}", tid.0)))
                        .outline()
                        .xsmall()
                        .icon(IconName::FolderOpen)
                        .label("Move folder…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.prompt_change_tab_folder(tid, window, cx);
                        })),
                )
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .child(section_block(
            "Workspaces & base folders",
            Some("Move any tab or workspace to a different base folder, or organize tabs into Rail groups."),
            tokens,
            div()
                .flex()
                .flex_col()
                .children(workspace_rows)
                .into_any_element(),
        ))
        .child(section_block(
            "Updates",
            Some("Automatically check and install releases from justinhandsman/term-emu (SHA-256 verified)."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .bg(tokens.hover_bg.opacity(0.65))
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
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
                                        .text_color(tokens.text)
                                        .child(format!("TermEmu v{}", term_core::CURRENT_VERSION)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(status_color)
                                        .child(status_text),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .when_some(release_url, |d, url| {
                                    d.child(
                                        Button::new("updates-open-notes")
                                            .ghost()
                                            .xsmall()
                                            .label("Release notes")
                                            .on_click(move |_, _, _| {
                                                let _ = std::process::Command::new("/usr/bin/open")
                                                    .arg(&url)
                                                    .spawn();
                                            }),
                                    )
                                })
                                .child(update_action_btn),
                        ),
                )
                .child(setting_row(
                    "Auto-check on launch",
                    Some("Quietly look for newer GitHub Releases after startup."),
                    tokens,
                    Switch::new("sw-auto-updates")
                        .checked(settings.auto_check_updates)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.auto_check_updates = val, cx);
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Session restore",
            Some("Automatically save open tabs, split panes, directories, custom titles, and color tags."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Restore previous workspace on launch",
                    Some("Reopen your last tabs and split layout automatically when TermEmu starts."),
                    tokens,
                    Switch::new("sw-restore-session")
                        .checked(settings.restore_session_on_launch)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.mutate_settings(|s| s.restore_session_on_launch = val, cx);
                            if val {
                                this.schedule_session_save(cx);
                            }
                        }))
                        .into_any_element(),
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Configuration",
            Some("All layout, theme, shortcut, and terminal preferences persist automatically."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .bg(tokens.hover_bg.opacity(0.65))
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(path_str),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("sessions-open-json")
                                .outline()
                                .xsmall()
                                .icon(IconName::Braces)
                                .label("Inspect in viewer")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings_json_in_viewer(window, cx);
                                })),
                        )
                        .child(
                            Button::new("sessions-reset-all")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RotateCcw)
                                .label("Reset to defaults")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reset_settings_to_default(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_search_results_page(
    query: &str,
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let mut hits: Vec<(&'static str, &'static str, SettingsCategory)> = Vec::new();
    let entries: &[(&'static str, &'static str, SettingsCategory)] = &[
        ("Workspace layout (Rail, Float, Studio, Dock, Zen, Deck, Focus, Edge)", "Appearance", SettingsCategory::Appearance),
        ("Window material (Glass, Clear, Solid)", "Appearance", SettingsCategory::Appearance),
        ("Design presets (visual workspace previews)", "Appearance", SettingsCategory::Appearance),
        ("Color schemes & accent override (26 palettes)", "Appearance", SettingsCategory::Appearance),
        ("Window, pane opacity & chrome contrast", "Appearance", SettingsCategory::Appearance),
        ("Rounded panes, corner radius, horizontal/vertical padding & pane gap", "Appearance", SettingsCategory::Appearance),
        ("Color adjustments (Brightness, Contrast, Gamma, Saturation, Vibrance, Warmth)", "Appearance", SettingsCategory::Appearance),
        ("Reduce motion", "Appearance", SettingsCategory::Appearance),
        ("Font family picker, font size & line height", "Terminal", SettingsCategory::Terminal),
        ("Native Prompt Studio (14 zsh presets, colors, shapes, segments)", "Terminal", SettingsCategory::Terminal),
        ("Cursor shape, cursor blink & bell behavior", "Terminal", SettingsCategory::Terminal),
        ("Multiline paste guard, copy on select, trim whitespace & word boundaries", "Terminal", SettingsCategory::Terminal),
        ("Scrollbar visibility & scroll speed multiplier", "Terminal", SettingsCategory::Terminal),
        ("Default shell, startup directory & confirm close running pane", "Terminal", SettingsCategory::Terminal),
        ("Agent opens (Split, Replace, New tab) & Visual Agent (ACP) vs CLI Terminal", "Agent", SettingsCategory::Agent),
        ("Agent layout presets (Editorial, Timeline, Terminal, Dialogue, Cards, Ledger, Cells, Whisper), Fold work, Fold thinking, Thought lines, Visible chats & Context line", "Agent", SettingsCategory::Agent),
        ("Agent Appearance (Backdrop, Welcome hero, Transcript width, Density, Font size, User bubble, Composer shape)", "Agent", SettingsCategory::Agent),
        ("Models & Providers (Google, Anthropic, OpenAI, Fireworks tiers, Prompt cache, WebSockets, Model roles)", "Agent", SettingsCategory::Agent),
        ("OMP compaction sliders (threshold %, reserve tokens, keep recent, mid-turn, extended context) & retry backoff", "Agent", SettingsCategory::Agent),
        ("OMP tools, todo reminders, prewalk handoff, binary path, LSP diagnostics, memory backend, subagents, LayerFS & Ephemeral Sandbox isolation", "Agent", SettingsCategory::Agent),
        ("Provider onboarding & setup (Anthropic, OpenAI, Codex, Gemini, Copilot, Bedrock, Vertex, OpenRouter, Ollama & Search keys)", "Agent", SettingsCategory::Agent),
        ("All OMP settings (727 dynamic keys, search, modified overrides & reset)", "Agent", SettingsCategory::Agent),
        ("Show hidden files & auto-hide Files sidebar on open", "Files & viewer", SettingsCategory::FilesAndViewer),
        ("Code editor line numbers, font size, tab size, spaces, word wrap & save options", "Files & viewer", SettingsCategory::FilesAndViewer),
        ("Agent notification hooks (Antigravity, Claude, Codex, Gemini)", "Notifications", SettingsCategory::Notifications),
        ("Floating notification toasts & sticky input alerts", "Notifications", SettingsCategory::Notifications),
        ("macOS desktop banners & notification sounds", "Notifications", SettingsCategory::Notifications),
        ("Do Not Disturb & agent BEL promotion", "Notifications", SettingsCategory::Notifications),
        ("Custom editable keyboard shortcuts & conflict detection", "Keyboard", SettingsCategory::Keyboard),
        ("Restore previous tabs & splits on launch", "Sessions", SettingsCategory::Sessions),
        ("settings.json configuration path", "Sessions", SettingsCategory::Sessions),
        ("Check for updates (GitHub Releases)", "Sessions", SettingsCategory::Sessions),
    ];
    for e in entries {
        if e.0.to_lowercase().contains(query) || e.1.to_lowercase().contains(query) {
            hits.push(*e);
        }
    }

    let omp_hits: Vec<&OmpConfigEntry> = shell
        .omp_live_config
        .entries
        .iter()
        .filter(|e| {
            e.key.to_lowercase().contains(query)
                || e.description.to_lowercase().contains(query)
        })
        .take(25)
        .collect();

    let theme_hits: Vec<&'static ThemePack> = THEME_PACKS
        .iter()
        .filter(|p| p.name.to_lowercase().contains(query) || p.subtitle.to_lowercase().contains(query))
        .collect();

    if hits.is_empty() && omp_hits.is_empty() && theme_hits.is_empty() {
        return div()
            .py(px(36.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .child(
                Icon::new(IconName::Search)
                    .size(px(18.0))
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(tokens.text_muted)
                    .child("No matching settings"),
            )
            .into_any_element();
    }

    let hover_bg = tokens.hover_bg;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .when(!hits.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(hits.into_iter().map(|(label, section, cat)| {
                        div()
                            .id(SharedString::from(format!("sr-{}", label)))
                            .h(px(36.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_settings_category(cat, window, cx);
                            }))
                            .child(div().text_size(px(12.5)).text_color(tokens.text).child(label))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .child(section),
                            )
                    })),
            )
        })
        .when(!omp_hits.is_empty(), |el| {
            el.child(section_block(
                "Matching OMP settings",
                Some("Click any key to open and configure it in Agent → All OMP."),
                tokens,
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(omp_hits.into_iter().map(|entry| {
                        let key_jump = entry.key.clone();
                        let val_preview = entry.display_value();
                        div()
                            .id(SharedString::from(format!("sr-omp-{}", entry.key)))
                            .cursor_pointer()
                            .min_h(px(36.0))
                            .py(px(5.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.agent_settings_tab = AgentSettingsTab::AllOmp;
                                this.omp_all_search_query = key_jump.clone();
                                this.omp_all_only_modified = false;
                                this.omp_all_type_filter = None;
                                this.settings_controls.omp_all_search_input.update(cx, |s, cx| {
                                    s.set_value(key_jump.clone(), window, cx);
                                });
                                this.settings_search_query.clear();
                                this.settings_controls.search_input.update(cx, |s, cx| {
                                    s.set_value("", window, cx);
                                });
                                this.select_settings_category(SettingsCategory::Agent, window, cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.8))
                                            .text_color(tokens.text)
                                            .child(entry.key.clone()),
                                    )
                                    .when(!entry.description.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_muted)
                                                .child(entry.description.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(tokens.hover_bg.opacity(0.75))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.2))
                                    .text_color(tokens.text_muted)
                                    .child(val_preview),
                            )
                    }))
                    .into_any_element(),
            ))
        })
        .when(!theme_hits.is_empty(), |el| {
            let hit_rows: Vec<AnyElement> = theme_hits
                .chunks(2)
                .map(|pair| {
                    div()
                        .w_full()
                        .flex()
                        .gap(px(10.0))
                        .children(pair.iter().map(|p| {
                            render_theme_swatch_card(p, settings.theme_id == p.id, tokens, cx)
                        }))
                        .when(pair.len() == 1, |d| d.child(div().flex_1().min_w_0()))
                        .into_any_element()
                })
                .collect();
            el.child(section_block(
                "Matching color schemes",
                None,
                tokens,
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(hit_rows)
                    .into_any_element(),
            ))
        })
        .into_any_element()
}
