//! TermEmu Settings — Apple / Geist Editorial architecture.
//!
//! Organized into 3 clear sidebar groups and 11 focused pages (zero nested sub-tabs):
//! - **Workspace**: Appearance, Terminal, Prompt, Files & Editor
//! - **Agents**: Agents & Chat, Providers & Keys, Isolation & Tools, OMP Config
//! - **System**: Notifications, Keyboard, Sessions & Perf
//!
//! Includes true inline search (editable controls directly in results), a live
//! `Modified (N)` filter with per-setting inline Reset, collapsible visual galleries,
//! and 2-step guarded global reset.

pub mod agents_chat;
pub mod appearance;
pub mod components;
pub mod files;
pub mod isolation;
pub mod keyboard;
pub mod notifications;
pub mod omp_config;
pub mod prompt;
pub mod providers;
pub mod search;
pub mod sessions_perf;
pub mod terminal;

use crate::motion::sample_enter;
use crate::shell::ShellView;
use crate::theme::{AppThemeState, FontPickerFilter, ThemeCategory, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, CursorStyle, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use std::collections::HashSet;
use term_core::{
    AppSettings, DEFAULT_SEMANTIC_ESCAPE_CHARS, LayoutMode, MAX_AGENT_FONT_SIZE, MAX_RAIL_WIDTH,
    MIN_AGENT_FONT_SIZE, MIN_RAIL_WIDTH, PaneId, RailSide,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsGroup {
    Workspace,
    Agents,
    System,
}

impl SettingsGroup {
    pub const ALL: &[Self] = &[Self::Workspace, Self::Agents, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::Agents => "Agents",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Terminal,
    Prompt,
    FilesAndEditor,
    AgentsAndChat,
    ProvidersAndKeys,
    IsolationAndTools,
    OmpConfig,
    Notifications,
    Keyboard,
    SessionsAndPerf,
}

impl SettingsCategory {
    pub const ALL: &[Self] = &[
        Self::Appearance,
        Self::Terminal,
        Self::Prompt,
        Self::FilesAndEditor,
        Self::AgentsAndChat,
        Self::ProvidersAndKeys,
        Self::IsolationAndTools,
        Self::OmpConfig,
        Self::Notifications,
        Self::Keyboard,
        Self::SessionsAndPerf,
    ];

    pub fn group(self) -> SettingsGroup {
        match self {
            Self::Appearance | Self::Terminal | Self::Prompt | Self::FilesAndEditor => {
                SettingsGroup::Workspace
            }
            Self::AgentsAndChat
            | Self::ProvidersAndKeys
            | Self::IsolationAndTools
            | Self::OmpConfig => SettingsGroup::Agents,
            Self::Notifications | Self::Keyboard | Self::SessionsAndPerf => SettingsGroup::System,
        }
    }

    pub fn in_group(group: SettingsGroup) -> impl Iterator<Item = Self> {
        Self::ALL.iter().copied().filter(move |c| c.group() == group)
    }

    pub fn is_agent_category(self) -> bool {
        self.group() == SettingsGroup::Agents
    }

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|c| *c == self)
            .unwrap_or(0)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Prompt => "Prompt",
            Self::FilesAndEditor => "Files & Editor",
            Self::AgentsAndChat => "Agents & Chat",
            Self::ProvidersAndKeys => "Providers & Keys",
            Self::IsolationAndTools => "Isolation & Tools",
            Self::OmpConfig => "OMP Config",
            Self::Notifications => "Notifications",
            Self::Keyboard => "Keyboard",
            Self::SessionsAndPerf => "Sessions & Perf",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Layout, material, color scheme, accent, and geometry.",
            Self::Terminal => "Typography, cursor, links, scrollback, and shell defaults.",
            Self::Prompt => "Zero-fork pure-zsh Native Prompt Studio.",
            Self::FilesAndEditor => "Explorer sidebar and built-in code editor.",
            Self::AgentsAndChat => "Default agent, chat presets, fold work, cards, and binaries.",
            Self::ProvidersAndKeys => "Encrypted Vault API keys, CLI sign-in, providers, and reasoning.",
            Self::IsolationAndTools => "Compaction, retries, MCP servers, LayerFS, and sandboxing.",
            Self::OmpConfig => "Live schema synced with ~/.omp/agent/config.yml.",
            Self::Notifications => "Agent lifecycle hooks, toasts, macOS banners, and sounds.",
            Self::Keyboard => "Custom keybindings and conflict detection.",
            Self::SessionsAndPerf => "Session restore, daemon, performance diagnostics, and updates.",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::SquareTerminal,
            Self::Prompt => IconName::Terminal,
            Self::FilesAndEditor => IconName::FileCode,
            Self::AgentsAndChat => IconName::MessageCircle,
            Self::ProvidersAndKeys => IconName::KeyRound,
            Self::IsolationAndTools => IconName::Layers,
            Self::OmpConfig => IconName::SlidersHorizontal,
            Self::Notifications => IconName::Bell,
            Self::Keyboard => IconName::Keyboard,
            Self::SessionsAndPerf => IconName::Gauge,
        }
    }

    pub fn shortcut_hint(self) -> Option<&'static str> {
        match self {
            Self::Appearance => Some("⌘1"),
            Self::Terminal => Some("⌘2"),
            Self::Prompt => Some("⌘3"),
            Self::FilesAndEditor => Some("⌘4"),
            Self::AgentsAndChat => Some("⌘5"),
            Self::ProvidersAndKeys => Some("⌘6"),
            Self::IsolationAndTools => Some("⌘7"),
            Self::OmpConfig => Some("⌘8"),
            Self::Notifications => Some("⌘9"),
            Self::Keyboard | Self::SessionsAndPerf => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeFilter {
    #[default]
    All,
    Category(ThemeCategory),
    Custom,
}

impl ThemeFilter {
    pub const ALL_FILTERS: &[Self] = &[
        Self::All,
        Self::Category(ThemeCategory::Glass),
        Self::Category(ThemeCategory::Midnight),
        Self::Category(ThemeCategory::WarmCraft),
        Self::Category(ThemeCategory::Vivid),
        Self::Category(ThemeCategory::Daylight),
        Self::Custom,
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
            Self::Custom => "Custom",
        }
    }

    pub fn matches_dynamic(self, pack: &crate::theme::DynamicThemePack) -> bool {
        match self {
            Self::All => true,
            Self::Custom => pack.source != crate::theme::ThemeSource::BuiltIn,
            Self::Category(cat) => {
                if pack.source == crate::theme::ThemeSource::BuiltIn {
                    crate::theme::THEME_PACKS
                        .iter()
                        .find(|p| p.id == pack.id)
                        .is_some_and(|p| p.category == cat)
                } else {
                    cat == ThemeCategory::Daylight
                        && pack.appearance == term_core::AppearanceMode::Light
                }
            }
        }
    }
}

/// Live UI-only state for the Settings workspace (disclosures, filters, confirmations,
/// and cached daemon status so render never blocks on I/O).
#[derive(Debug, Clone)]
pub struct SettingsUiState {
    pub open_disclosures: HashSet<&'static str>,
    pub modified_only: bool,
    pub confirm_global_reset: bool,
    pub confirm_reset_shortcuts: bool,
    pub daemon_status_text: Option<String>,
    pub daemon_running: bool,
    pub font_picker_open: bool,
    pub font_picker_filter: FontPickerFilter,
    pub font_search_query: String,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        let mut open = HashSet::new();
        // Color schemes gallery open by default so first-time appearance customization is effortless.
        open.insert("appearance-themes");
        Self {
            open_disclosures: open,
            modified_only: false,
            confirm_global_reset: false,
            confirm_reset_shortcuts: false,
            daemon_status_text: None,
            daemon_running: false,
            font_picker_open: false,
            font_picker_filter: FontPickerFilter::Monospace,
            font_search_query: String::new(),
        }
    }
}

impl SettingsUiState {
    pub fn is_open(&self, key: &'static str) -> bool {
        self.open_disclosures.contains(key)
    }

    pub fn toggle_disclosure(&mut self, key: &'static str) {
        if !self.open_disclosures.remove(key) {
            self.open_disclosures.insert(key);
        }
    }
}

/// Retained `gpui_kit::component` form state owned by `ShellView` (never recreated in `render`).
pub struct SettingsControls {
    pub content_scroll: ScrollHandle,
    pub search_input: Entity<InputState>,
    pub font_search_input: Entity<InputState>,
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
    pub bg_opacity_slider: Entity<SliderState>,
    pub bg_scrim_slider: Entity<SliderState>,
    pub rail_width_slider: Entity<SliderState>,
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
    pub agent_font_size: Entity<SliderState>,
    pub agent_emu_binary_input: Entity<InputState>,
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
        let font_search_input = make_input("Search installed & coding fonts…", "", window, cx);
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
        let prompt_glyph_input =
            make_input("Default (❯)", &initial.prompt.custom_prompt_glyph, window, cx);
        let shortcut_search_input = make_input("Filter shortcuts by command or key…", "", window, cx);
        let agent_emu_binary_input = make_input(
            "Auto-detect bundled `emu` or on PATH",
            initial.agent_emu_binary.as_deref().unwrap_or(""),
            window,
            cx,
        );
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
        let omp_all_search_input = make_input("Filter OMP keys & descriptions…", "", window, cx);
        let omp_all_edit_input = make_input("Value (Enter to save)", "", window, cx);
        let omp_provider_search_input = make_input("Search providers or env vars…", "", window, cx);

        let window_opacity = make_slider(0.25, 1.0, 0.01, initial.window_opacity, cx);
        let pane_opacity = make_slider(0.25, 1.0, 0.01, initial.pane_opacity, cx);
        let unfocused_opacity = make_slider(0.55, 1.0, 0.01, initial.unfocused_pane_opacity, cx);
        let chrome_contrast = make_slider(0.70, 1.40, 0.05, initial.chrome_contrast, cx);
        let pane_radius = make_slider(0.0, 24.0, 1.0, initial.pane_radius, cx);
        let pane_padding = make_slider(4.0, 24.0, 1.0, initial.pane_padding, cx);
        let pane_padding_y = make_slider(4.0, 24.0, 1.0, initial.pane_padding_y, cx);
        let pane_margin = make_slider(0.0, 24.0, 1.0, initial.pane_margin, cx);
        let bg_opacity_slider = make_slider(0.0, 1.0, 0.01, initial.background_image.opacity, cx);
        let bg_scrim_slider = make_slider(0.0, 0.95, 0.01, initial.background_image.scrim, cx);
        let rail_width_slider =
            make_slider(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH, 4.0, initial.rail_width, cx);
        let brightness = make_slider(-0.35, 0.35, 0.01, initial.color_adjustments.brightness, cx);
        let contrast = make_slider(-0.35, 0.35, 0.01, initial.color_adjustments.contrast, cx);
        let gamma = make_slider(0.70, 1.40, 0.01, initial.color_adjustments.gamma, cx);
        let saturation = make_slider(-1.0, 0.60, 0.01, initial.color_adjustments.saturation, cx);
        let vibrance = make_slider(-0.50, 0.50, 0.01, initial.color_adjustments.vibrance, cx);
        let warmth = make_slider(-0.35, 0.35, 0.01, initial.color_adjustments.warmth, cx);
        let font_size = make_slider(9.0, 26.0, 0.5, initial.font_size, cx);
        let line_height = make_slider(1.05, 1.70, 0.02, initial.line_height_multiplier, cx);
        let scroll_speed = make_slider(50.0, 250.0, 10.0, initial.scroll_speed_percent as f32, cx);
        let viewer_font_size = make_slider(10.0, 18.0, 0.5, initial.viewer_font_size, cx);
        let app_zoom = make_slider(0.80, 1.30, 0.02, initial.app_zoom, cx);
        let agent_font_size = make_slider(
            MIN_AGENT_FONT_SIZE,
            MAX_AGENT_FONT_SIZE,
            0.5,
            initial.agent_font_size,
            cx,
        );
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
        subs.push(cx.subscribe(&font_search_input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = state.read(cx).value().to_string();
                if this.settings_ui.font_search_query != q {
                    this.settings_ui.font_search_query = q;
                    cx.notify();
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
        subs.push(cx.subscribe(&agent_emu_binary_input, |this, state, ev: &InputEvent, cx| {
            if this.settings_controls.syncing {
                return;
            }
            if matches!(ev, InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_string();
                let next = (!raw.is_empty()).then_some(raw);
                if cx.global::<AppThemeState>().settings.agent_emu_binary != next {
                    this.mutate_settings(|s| s.agent_emu_binary = next, cx);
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
        subs.push(cx.subscribe(
            &agent_antigravity_binary_input,
            |this, state, ev: &InputEvent, cx| {
                if this.settings_controls.syncing {
                    return;
                }
                if matches!(
                    ev,
                    InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }
                ) {
                    let raw = state.read(cx).value().trim().to_string();
                    let next = (!raw.is_empty()).then_some(raw);
                    if cx.global::<AppThemeState>().settings.agent_antigravity_binary != next {
                        this.mutate_settings(|s| s.agent_antigravity_binary = next, cx);
                    }
                }
            },
        ));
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
        subs.push(cx.subscribe(
            &agent_layerfs_store_input,
            |this, state, ev: &InputEvent, cx| {
                if this.settings_controls.syncing {
                    return;
                }
                if matches!(
                    ev,
                    InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }
                ) {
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
            },
        ));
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
        subs.push(cx.subscribe(
            &omp_provider_search_input,
            |this, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let q = state.read(cx).value().to_string();
                    if this.omp_provider_search_query != q {
                        this.omp_provider_search_query = q;
                        cx.notify();
                    }
                }
            },
        ));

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
        bind_slider!(bg_opacity_slider, |s: &mut AppSettings, v| {
            s.background_image.opacity = v;
        });
        bind_slider!(bg_scrim_slider, |s: &mut AppSettings, v| {
            s.background_image.scrim = v;
        });
        bind_slider!(rail_width_slider, |s: &mut AppSettings, v| {
            s.rail_width = v;
        });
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
        bind_slider!(agent_font_size, |s: &mut AppSettings, v: f32| {
            s.agent_font_size =
                ((v * 2.0).round() / 2.0).clamp(MIN_AGENT_FONT_SIZE, MAX_AGENT_FONT_SIZE);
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
            font_search_input,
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
            bg_opacity_slider,
            bg_scrim_slider,
            rail_width_slider,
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
            agent_font_size,
            agent_emu_binary_input,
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
        set_val!(self.bg_opacity_slider, settings.background_image.opacity);
        set_val!(self.bg_scrim_slider, settings.background_image.scrim);
        set_val!(self.rail_width_slider, settings.rail_width);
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
        set_val!(self.agent_font_size, settings.agent_font_size);
        set_text!(
            self.default_shell_input,
            settings.default_shell.as_deref().unwrap_or("")
        );
        set_text!(self.startup_dir_input, &settings.startup_directory);
        set_text!(self.semantic_chars_input, &settings.semantic_escape_chars);
        set_text!(self.prompt_glyph_input, &settings.prompt.custom_prompt_glyph);
        set_text!(
            self.agent_emu_binary_input,
            settings.agent_emu_binary.as_deref().unwrap_or("")
        );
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

/// Layered Escape dismissal inside Settings:
/// 1. Cancel shortcut recording or inline OMP key edit
/// 2. Clear active search query
/// 3. Clear Modified-only filter
/// 4. Close the Settings pane
pub fn handle_settings_escape(
    shell: &mut ShellView,
    pane_id: PaneId,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> bool {
    if shell.recording_shortcut_id.take().is_some() {
        cx.notify();
        return true;
    }
    if shell.omp_all_editing_key.take().is_some() {
        cx.notify();
        return true;
    }
    if !shell.settings_search_query.is_empty() {
        shell.settings_search_query.clear();
        shell
            .settings_controls
            .search_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        cx.notify();
        return true;
    }
    if shell.settings_ui.modified_only {
        shell.settings_ui.modified_only = false;
        cx.notify();
        return true;
    }
    shell.close_pane_by_id(pane_id, window, cx);
    true
}

/// Top-level Apple / Geist Editorial Settings view.
pub fn render_settings_pane(
    shell: &ShellView,
    pane_id: PaneId,
    full_page: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let settings = cx.global::<AppThemeState>().settings.clone();
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let is_dark = tokens.is_dark;

    let query = shell.settings_search_query.trim().to_lowercase();
    let is_searching = !query.is_empty();
    let modified_only = !is_searching && shell.settings_ui.modified_only;
    let active_cat = shell.settings_category;
    let modified_count =
        search::count_modified_settings_with_omp(&settings, &shell.omp_live_config);
    let compact_split = !full_page;
    let is_maximized = shell.is_settings_maximized();
    let is_peeking = shell.settings_peeking;

    let page_key = SharedString::from(format!(
        "settings-page-{}-{}",
        active_cat.index(),
        modified_only as u8
    ));
    let page_fade = sample_enter(page_key, 130, window, cx).clamp(0.0, 1.0);

    let hover_bg = tokens.hover_bg;
    let plate_bg = components::neutral_plate_bg(&tokens);
    let border_subtle = tokens.border_subtle;

    let nav_rail_bg = if tokens.pane_bg.a >= 0.99 {
        crate::theme::mix_hsla(
            tokens.pane_bg,
            Hsla::black(),
            if is_dark { 0.14 } else { 0.025 },
        )
    } else {
        tokens.rail_bg
    };

    let in_float = settings.layout == LayoutMode::Float;
    let in_right_rail =
        settings.layout == LayoutMode::Rail && settings.rail_side == RailSide::Right;

    // Quiet grouped navigation rail with neutral selection plate (no rainbow / accent wash).
    let nav_groups = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .children(SettingsGroup::ALL.iter().copied().map(|group| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(8.0))
                        .pb(px(3.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_faint)
                        .child(group.label()),
                )
                .children(SettingsCategory::in_group(group).map(|cat| {
                    let selected = !is_searching && !modified_only && active_cat == cat;
                    div()
                        .id(SharedString::from(format!("settings-nav-{}", cat.index())))
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .cursor(CursorStyle::PointingHand)
                        .when(selected, |d| d.bg(plate_bg))
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings_ui.modified_only = false;
                            this.settings_ui.confirm_global_reset = false;
                            this.select_settings_category(cat, window, cx);
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(cat.icon())
                                        .size(px(13.0))
                                        .text_color(if selected {
                                            tokens.text
                                        } else {
                                            tokens.text_faint
                                        }),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.2))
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
                        .when_some(cat.shortcut_hint(), |el, hint| {
                            el.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(
                                        tokens.text_faint.opacity(if selected { 0.8 } else { 0.42 }),
                                    )
                                    .child(hint),
                            )
                        })
                }))
        }));

    // Guarded 2-step global reset control in sidebar footer.
    let reset_footer_el: AnyElement = if shell.settings_ui.confirm_global_reset {
        div()
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(tokens.danger.opacity(0.10))
            .border_1()
            .border_color(tokens.danger.opacity(0.32))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.danger)
                    .child("Reset all TermEmu settings?"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("settings-reset-confirm")
                            .label("Reset all")
                            .danger()
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings_ui.confirm_global_reset = false;
                                this.settings_ui.modified_only = false;
                                this.reset_settings_to_default(window, cx);
                            })),
                    )
                    .child(
                        Button::new("settings-reset-cancel")
                            .label("Cancel")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_ui.confirm_global_reset = false;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    } else {
        div()
            .id("settings-reset-btn")
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(8.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_ui.confirm_global_reset = true;
                cx.notify();
            }))
            .child(
                Icon::new(IconName::RotateCcw)
                    .size(px(12.0))
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .text_size(px(11.8))
                    .text_color(tokens.text_muted)
                    .child("Reset defaults…"),
            )
            .into_any_element()
    };

    let sidebar = div()
        .w(px(224.0))
        .h_full()
        .flex_none()
        .bg(nav_rail_bg)
        .border_r_1()
        .border_color(border_subtle)
        .px(px(10.0))
        .pt(px(if in_float {
            52.0
        } else if in_right_rail {
            36.0
        } else {
            14.0
        }))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        // Flat bottom-hairline search row (no heavy boxed well)
        .child(
            div()
                .w_full()
                .flex_none()
                .pb(px(4.0))
                .border_b_1()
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
        // Scrollable grouped navigation
        .child(
            div()
                .id("settings-sidebar-nav-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pr(px(2.0))
                .child(nav_groups),
        )
        // Compact utility footer (zero redundant status card)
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
                        .rounded(px(6.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_json_in_viewer(window, cx);
                        }))
                        .child(
                            Icon::new(IconName::Braces)
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .text_size(px(11.8))
                                .text_color(tokens.text_muted)
                                .child("Open settings.json"),
                        ),
                )
                .child(reset_footer_el),
        );

    let modified_toggle = components::choice_chip(
        "settings-modified-filter-btn",
        if modified_count > 0 {
            format!("Modified ({modified_count})")
        } else {
            "Modified".to_string()
        },
        modified_only,
        &tokens,
        |this, window, cx| {
            this.settings_ui.modified_only = !this.settings_ui.modified_only;
            this.settings_search_query.clear();
            this.settings_controls
                .search_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            this.settings_controls
                .content_scroll
                .set_offset(gpui_kit::point(px(0.0), px(0.0)));
            cx.notify();
        },
        cx,
    );

    // Hold-to-Peek control: mouse down reveals the live workspace underneath; releasing
    // inside OR outside restores Settings cleanly.
    let peek_control = div()
        .id("settings-peek-btn")
        .h(px(26.0))
        .px(px(if compact_split { 7.5 } else { 9.0 }))
        .rounded(px(6.0))
        .cursor(CursorStyle::PointingHand)
        .bg(if is_peeking {
            plate_bg
        } else {
            Hsla::transparent_black()
        })
        .border_1()
        .border_color(if is_peeking {
            tokens.border_strong
        } else {
            border_subtle
        })
        .when(!is_peeking, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .gap(px(5.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.set_settings_peeking(true, cx);
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.set_settings_peeking(false, cx);
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.set_settings_peeking(false, cx);
            }),
        )
        .child(
            Icon::new(IconName::Eye)
                .size(px(12.5))
                .text_color(if is_peeking {
                    tokens.text
                } else {
                    tokens.text_muted
                }),
        )
        .when(!compact_split, |el| {
            el.child(
                div()
                    .text_size(px(11.3))
                    .font_weight(if is_peeking {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if is_peeking {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .child("Peek"),
            )
        });

    let split_full_toggle = Button::new("settings-split-full-toggle")
        .icon(if is_maximized {
            IconName::Columns2
        } else {
            IconName::Maximize2
        })
        .ghost()
        .xsmall()
        .when(!compact_split, |btn| {
            btn.label(if is_maximized { "Split" } else { "Full" })
        })
        .accessibility_label(if is_maximized {
            "Show live split preview"
        } else {
            "Expand Settings full width"
        })
        .tooltip(if is_maximized {
            "Switch to side-by-side live preview"
        } else {
            "Expand Settings full width"
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_settings_maximize(cx);
        }));

    // Quiet editorial header (zero rainbow gradient bar).
    let header = div()
        .w_full()
        .flex_none()
        .h(px(if in_float { 96.0 } else { 58.0 }))
        .pt(px(if in_float { 42.0 } else { 2.0 }))
        .px(px(if compact_split { 18.0 } else { 28.0 }))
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
                .gap(px(1.5))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child(if is_searching {
                            format!("Search: {}", shell.settings_search_query.trim())
                        } else if modified_only {
                            format!("Modified settings ({modified_count})")
                        } else {
                            active_cat.label().to_string()
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.2))
                        .text_color(tokens.text_muted)
                        .truncate()
                        .child(if is_searching {
                            "Edit matching settings inline or jump to any section.".to_string()
                        } else if modified_only {
                            "Every setting currently customized from TermEmu defaults.".to_string()
                        } else {
                            active_cat.subtitle().to_string()
                        }),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(peek_control)
                .child(split_full_toggle)
                .child(modified_toggle)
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

    let compact_nav_bar = compact_split.then(|| {
        div()
            .w_full()
            .px(px(14.0))
            .py(px(7.0))
            .flex_none()
            .bg(nav_rail_bg)
            .border_b_1()
            .border_color(border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(3.0))
                    .children(SettingsCategory::ALL.iter().copied().map(|cat| {
                        let selected = !is_searching && !modified_only && active_cat == cat;
                        div()
                            .id(SharedString::from(format!("settings-top-nav-{}", cat.index())))
                            .h(px(25.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .cursor(CursorStyle::PointingHand)
                            .when(selected, |d| d.bg(plate_bg))
                            .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings_ui.modified_only = false;
                                this.select_settings_category(cat, window, cx);
                            }))
                            .child(
                                Icon::new(cat.icon())
                                    .size(px(11.5))
                                    .text_color(if selected {
                                        tokens.text
                                    } else {
                                        tokens.text_faint
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.2))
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
                    .w(px(172.0))
                    .flex_none()
                    .border_b_1()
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
        search::render_search_results_page(&query, shell, &settings, &tokens, window, cx)
    } else if modified_only {
        search::render_modified_settings_page(shell, &settings, &tokens, window, cx)
    } else {
        match active_cat {
            SettingsCategory::Appearance => appearance::render(shell, &settings, &tokens, cx),
            SettingsCategory::Terminal => terminal::render(shell, &settings, &tokens, cx),
            SettingsCategory::Prompt => prompt::render(shell, &settings, &tokens, cx),
            SettingsCategory::FilesAndEditor => files::render(shell, &settings, &tokens, cx),
            SettingsCategory::AgentsAndChat => {
                agents_chat::render(shell, &settings, &tokens, window, cx)
            }
            SettingsCategory::ProvidersAndKeys => {
                providers::render(shell, &settings, &tokens, window, cx)
            }
            SettingsCategory::IsolationAndTools => {
                isolation::render(shell, &settings, &tokens, cx)
            }
            SettingsCategory::OmpConfig => omp_config::render(shell, &settings, &tokens, cx),
            SettingsCategory::Notifications => {
                notifications::render(shell, &settings, &tokens, cx)
            }
            SettingsCategory::Keyboard => keyboard::render(shell, &settings, &tokens, cx),
            SettingsCategory::SessionsAndPerf => {
                sessions_perf::render(shell, &settings, &tokens, cx)
            }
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
                .py(px(if compact_split { 16.0 } else { 22.0 }))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .relative()
                                .top(px((1.0 - page_fade) * 4.0))
                                .opacity(page_fade)
                                .w_full()
                                .max_w(px(740.0))
                                .pb(px(40.0))
                                .child(page_body),
                        ),
                ),
        )
        .vertical_scrollbar(&shell.settings_controls.content_scroll);

    let compact_footer = compact_split.then(|| {
        let reset_ctrl: AnyElement = if shell.settings_ui.confirm_global_reset {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.danger)
                        .child("Reset all settings?"),
                )
                .child(
                    Button::new("settings-compact-reset-confirm")
                        .label("Reset all")
                        .danger()
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settings_ui.confirm_global_reset = false;
                            this.settings_ui.modified_only = false;
                            this.reset_settings_to_default(window, cx);
                        })),
                )
                .child(
                    Button::new("settings-compact-reset-cancel")
                        .label("Cancel")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_ui.confirm_global_reset = false;
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            Button::new("settings-compact-reset-btn")
                .label("Reset defaults…")
                .icon(IconName::RotateCcw)
                .ghost()
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_ui.confirm_global_reset = true;
                    cx.notify();
                }))
                .into_any_element()
        };

        div()
            .w_full()
            .flex_none()
            .px(px(16.0))
            .py(px(7.0))
            .bg(nav_rail_bg)
            .border_t_1()
            .border_color(border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                Button::new("settings-compact-open-json-btn")
                    .label("Open settings.json")
                    .icon(IconName::Braces)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings_json_in_viewer(window, cx);
                    })),
            )
            .child(reset_ctrl)
            .into_any_element()
    });

    let main_col = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(compact_nav_bar, |d, bar| d.child(bar))
        .child(content_scroll)
        .when_some(compact_footer, |d, bar| d.child(bar));

    div()
        .id("settings-pane-root")
        .size_full()
        .bg(tokens.pane_bg)
        .overflow_hidden()
        .flex()
        .flex_row()
        .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            let ks = &ev.keystroke;
            if ks.key == "escape"
                && !ks.modifiers.platform
                && !ks.modifiers.control
                && !ks.modifiers.alt
                && !ks.modifiers.shift
                && handle_settings_escape(this, pane_id, window, cx)
            {
                cx.stop_propagation();
            }
        }))
        .when(!compact_split, |d| d.child(sidebar))
        .child(main_col)
        .into_any_element()
}
