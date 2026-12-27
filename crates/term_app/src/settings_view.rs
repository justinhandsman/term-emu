use crate::actions::{SHORTCUT_DEFS, effective_binding, format_keystroke_display};
use crate::agent_canvas::{
    effort_index_for_ratio, effort_slider_ratio_from_x, render_sailry_effort_track,
    thinking_effort_colors,
};
use crate::agent_pane::infer_provider_meta;
use crate::motion::{nav_spring, sample_enter, slider_spring, spring_f32};
use crate::provider_assets::render_provider_svg;
use crate::shell::{ShellView, UpdateState};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, DesignSchema, THEME_PACKS, ThemeCategory, ThemePack, mix_hsla,
    px, rgb_hex, theme_pack_by_id,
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
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy)]
struct SettingsThinkingSliderDrag;
use term_core::{
    AccentPreset, AgentBackdropStyle, AgentChatStyle, AgentComposerShape, AgentDensity,
    AgentDiffViewStyle, AgentHeroStyle, AgentInterfaceMode, AgentIsolationMode, AgentOpenPlacement,
    AgentToolDisplay, AgentTranscriptWidth, AgentUserBubbleStyle, AppSettings, AppearanceMode,
    BellBehavior, CloseOnExit, ColorAdjustments, CursorStyleSetting, DEFAULT_SEMANTIC_ESCAPE_CHARS,
    EPHEMERAL_SANDBOX_INSTALL_CMD, EditorKeymap, LAYERFS_INSTALL_CMD, LayoutMode,
    NOTIFICATION_SOUNDS, PaneId, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle,
    PromptFill, PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator,
    PromptShape, ScrollbarVisibility, UiDensity, WindowMaterial, build_isolation_mcp_servers,
    default_settings_path, discover_mcp_servers, play_notification_sound,
    resolve_notify_binary_path, resolve_omp_binary,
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
}

impl AgentSettingsTab {
    pub const ALL: &[Self] = &[
        Self::Chat,
        Self::Appearance,
        Self::Providers,
        Self::Compaction,
        Self::Isolation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat & General",
            Self::Appearance => "Appearance",
            Self::Providers => "Models & Providers",
            Self::Compaction => "Compaction",
            Self::Isolation => "Tools & Isolation",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Chat => IconName::MessageCircle,
            Self::Appearance => IconName::Palette,
            Self::Providers => IconName::Cpu,
            Self::Compaction => IconName::Gauge,
            Self::Isolation => IconName::Layers,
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
        set_text!(self.font_family_input, &settings.font_family);
        set_text!(
            self.default_shell_input,
            settings.default_shell.as_deref().unwrap_or("")
        );
        set_text!(self.startup_dir_input, &settings.startup_directory);
        set_text!(self.semantic_chars_input, &settings.semantic_escape_chars);
        set_text!(self.prompt_glyph_input, &settings.prompt.custom_prompt_glyph);
        self.syncing = false;
    }
}

/// Renders Settings as a full-page native workspace view with:
/// - Left navigation rail with spring-animated active pill (`nav_spring()`) and single-line search
/// - Integrated sticky top header with a high-visibility red `×` Close button
/// - Airy centered content canvas organized into elevated macOS-style grouped cards & 2-column grids
pub fn render_settings_pane(
    shell: &ShellView,
    pane_id: PaneId,
    full_page: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let settings = cx.global::<AppThemeState>().settings.clone();
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);

    // Sliding sidebar active indicator offset (matches 32px row + 3px gap = 35px pitch).
    let active_idx = shell.settings_category.index() as f32;
    let nav_y = spring_f32(
        "settings-nav-pill-y",
        active_idx * 35.0,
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
    let active_bg = tokens.active_bg;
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
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .bg(active_bg)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .w(px(2.5))
                            .h(px(14.0))
                            .ml(px(2.0))
                            .rounded_full()
                            .bg(accent),
                    ),
            )
        })
        .children(SettingsCategory::ALL.iter().copied().map(|cat| {
            let selected = !is_searching && active_cat == cat;
            div()
                .id(SharedString::from(format!("settings-nav-{}", cat.index())))
                .relative()
                .h(px(32.0))
                .pl(px(12.0))
                .pr(px(10.0))
                .rounded(px(8.0))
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
                        .gap(px(8.5))
                        .child(
                            Icon::new(cat.icon())
                                .size(px(14.0))
                                .text_color(if selected { accent } else { tokens.text_muted }),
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
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint.opacity(if selected { 0.80 } else { 0.48 }))
                        .child(cat.shortcut_hint()),
                )
        }));

    let nav_rail_bg = if is_dark {
        Hsla::white().opacity(0.024)
    } else {
        Hsla::black().opacity(0.025)
    };

    let sidebar = div()
        .w(px(220.0))
        .h_full()
        .flex_none()
        .bg(nav_rail_bg)
        .border_r_1()
        .border_color(border_subtle)
        .px(px(12.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            Icon::new(IconName::Settings)
                                .size(px(13.5))
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Settings"),
                        ),
                )
                .child(
                    div()
                        .px(px(5.5))
                        .h(px(18.0))
                        .rounded(px(4.5))
                        .bg(tokens.hover_bg.opacity(0.75))
                        .flex()
                        .items_center()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint)
                        .child("⌘,"),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .whitespace_nowrap()
                .child(
                    Input::new(&shell.settings_controls.search_input)
                        .small()
                        .cleanable(true)
                        .prefix(
                            Icon::new(IconName::Search)
                                .size(px(12.5))
                                .text_color(tokens.text_faint),
                        ),
                ),
        )
        .child(nav_group)
        .child(div().flex_1())
        .child(
            div()
                .pt(px(10.0))
                .border_t_1()
                .border_color(border_subtle)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .id("settings-open-json-btn")
                        .w_full()
                        .h(px(29.0))
                        .px(px(9.0))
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
                                .text_size(px(12.0))
                                .text_color(tokens.text_muted)
                                .child("Open settings.json"),
                        ),
                )
                .child(
                    div()
                        .id("settings-reset-btn")
                        .w_full()
                        .h(px(29.0))
                        .px(px(9.0))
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
                                .text_size(px(12.0))
                                .text_color(tokens.text_muted)
                                .child("Reset defaults"),
                        ),
                ),
        );

    let header = div()
        .h(px(56.0))
        .px(px(28.0))
        .flex_none()
        .border_b_1()
        .border_color(border_subtle)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(11.0))
                .min_w_0()
                .child(
                    div()
                        .w(px(30.0))
                        .h(px(30.0))
                        .flex_none()
                        .rounded(px(8.0))
                        .bg(accent.opacity(0.14))
                        .border_1()
                        .border_color(accent.opacity(0.28))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(if is_searching {
                                IconName::Search
                            } else {
                                active_cat.icon()
                            })
                            .size(px(14.5))
                            .text_color(accent),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.5))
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
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(if is_searching {
                                    "Filtered settings matching your query.".to_string()
                                } else {
                                    active_cat.subtitle().to_string()
                                }),
                        ),
                ),
        )
        .child({
            let danger_bg = kt.danger.opacity(0.18);
            let danger_hover = kt.danger.opacity(0.32);
            let danger_border = kt.danger.opacity(0.48);
            let danger_fg = kt.danger;
            div()
                .id("settings-close-btn")
                .w(px(28.0))
                .h(px(28.0))
                .flex_none()
                .rounded(px(8.0))
                .bg(danger_bg)
                .border_1()
                .border_color(danger_border)
                .hover(move |s| s.bg(danger_hover))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.recording_shortcut_id = None;
                    this.close_pane_by_id(pane_id, window, cx);
                }))
                .child(Icon::new(IconName::X).size(px(14.0)).text_color(danger_fg))
        });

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
                            .h(px(26.0))
                            .px(px(8.5))
                            .rounded(px(6.5))
                            .when(selected, |d| {
                                d.bg(active_bg)
                                    .border_1()
                                    .border_color(accent.opacity(0.45))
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
                div().w(px(184.0)).flex_none().whitespace_nowrap().child(
                    Input::new(&shell.settings_controls.search_input)
                        .small()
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
                .px(px(if compact_split { 18.0 } else { 28.0 }))
                .py(px(if compact_split { 16.0 } else { 22.0 }))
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
                                .max_w(px(820.0))
                                .pb(px(36.0))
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
                .px(px(3.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(12.5))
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
                .rounded(px(11.0))
                .bg(tokens.hover_bg.opacity(0.24))
                .border_1()
                .border_color(tokens.border_subtle)
                .p(px(16.0))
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
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(8.5))
        .bg(tokens.pane_bg.opacity(0.50))
        .border_1()
        .border_color(tokens.border_subtle)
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
                        .px(px(6.0))
                        .h(px(18.0))
                        .rounded(px(4.5))
                        .bg(tokens.hover_bg.opacity(0.75))
                        .flex()
                        .items_center()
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

fn segmented_control<const N: usize>(
    id_prefix: &'static str,
    options: [(&'static str, bool); N],
    on_pick: impl Fn(&mut ShellView, usize, &mut Context<ShellView>) + Copy + 'static,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let active_bg = tokens.active_bg;
    let hover_bg = tokens.hover_bg;
    let text_color = tokens.text;
    let muted = tokens.text_muted;

    div()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(tokens.hover_bg.opacity(0.70))
        .border_1()
        .border_color(tokens.border_subtle)
        .flex()
        .items_center()
        .gap(px(1.0))
        .children(options.into_iter().enumerate().map(|(idx, (label, active))| {
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .when(active, |d| d.bg(active_bg))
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

    div()
        .w_full()
        .rounded(px(settings.pane_radius.clamp(2.0, 14.0)))
        .bg(bg)
        .border_1()
        .border_color(tokens.border_strong)
        .overflow_hidden()
        .child(
            div()
                .h(px(26.0))
                .px(px(12.0))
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
            LayoutMode::Rail => div()
                .size_full()
                .flex()
                .gap(px(3.0))
                .child(div().w(px(14.0)).h_full().rounded(px(2.0)).bg(chrome))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.5))),
            LayoutMode::Float => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.0))
                .child(div().w(px(32.0)).h(px(5.5)).rounded_full().bg(accent.opacity(0.75)))
                .child(div().w_full().flex_1().rounded(px(2.0)).bg(chrome.opacity(0.45))),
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
            LayoutMode::Zen => div()
                .size_full()
                .relative()
                .rounded(px(2.5))
                .bg(chrome.opacity(0.42))
                .child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(div().w(px(18.0)).h(px(2.5)).rounded_full().bg(accent.opacity(0.55))),
                ),
            LayoutMode::Deck => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(div().w_full().h(px(4.5)).rounded(px(1.5)).bg(chrome))
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            div()
                                .w_full()
                                .flex_1()
                                .flex()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .rounded(px(2.0))
                                        .bg(accent.opacity(0.50)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .rounded(px(2.0))
                                        .bg(chrome.opacity(0.55)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex_1()
                                .flex()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .rounded(px(2.0))
                                        .bg(chrome.opacity(0.40)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .rounded(px(2.0))
                                        .bg(chrome.opacity(0.55)),
                                ),
                        ),
                ),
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
            LayoutMode::Edge => div()
                .size_full()
                .flex()
                .gap(px(3.0))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.5)))
                .child(
                    div()
                        .w(px(15.0))
                        .h_full()
                        .rounded(px(2.0))
                        .bg(chrome)
                        .p(px(2.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(div().w_full().h(px(6.0)).rounded(px(1.0)).bg(chrome))
                        .child(div().w_full().h(px(5.0)).rounded(px(1.0)).bg(accent.opacity(0.65))),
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
    let green = rgb_hex(pack.ansi[2]);
    let yellow = rgb_hex(pack.ansi[3]);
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

        LayoutMode::Zen => div()
            .relative()
            .size_full()
            .bg(term_bg.opacity(win_alpha))
            .p(px(10.0))
            .pt(px(18.0))
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w(px(28.0))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(accent.opacity(0.55)),
                    ),
            )
            .child(render_mini_term_lines(pack, &tokens.ui_mono, false))
            .into_any_element(),

        LayoutMode::Deck => {
            let make_tile = |name: &'static str, focused: bool, dot: Hsla| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(3.5))
                    .bg(term_bg.opacity(win_alpha))
                    .border_1()
                    .border_color(if focused {
                        accent.opacity(0.75)
                    } else {
                        subtle_line
                    })
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(11.0))
                            .px(px(4.0))
                            .bg(chrome_bg)
                            .border_b_1()
                            .border_color(subtle_line)
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().w(px(3.5)).h(px(3.5)).rounded_full().bg(dot))
                            .child(
                                div()
                                    .text_size(px(6.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child(name),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(4.0))
                            .py(px(2.5))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(6.5))
                            .text_color(muted_fg)
                            .child("➜ running…"),
                    )
            };
            div()
                .size_full()
                .bg(chrome_bg.opacity(win_alpha))
                .p(px(4.5))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .h(px(10.0))
                        .px(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(render_traffic_dots(4.0))
                        .child(
                            div()
                                .text_size(px(6.5))
                                .text_color(muted_fg)
                                .child("4 Live Agents"),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .flex()
                        .gap(px(4.0))
                        .child(make_tile("claude", true, accent))
                        .child(make_tile("codex", false, green)),
                )
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .flex()
                        .gap(px(4.0))
                        .child(make_tile("server", false, blue))
                        .child(make_tile("tests", false, yellow)),
                )
                .into_any_element()
        }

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

        LayoutMode::Edge => div()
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
                    .w(px(68.0))
                    .h_full()
                    .flex_none()
                    .bg(chrome_bg.opacity(win_alpha))
                    .border_l_1()
                    .border_color(subtle_line)
                    .p(px(5.5))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.5))
                            .child(
                                div()
                                    .h(px(13.0))
                                    .px(px(4.0))
                                    .rounded(px(3.0))
                                    .bg(accent.opacity(0.22))
                                    .flex()
                                    .items_center()
                                    .text_size(px(7.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child("term-emu"),
                            )
                            .child(
                                div()
                                    .px(px(4.0))
                                    .text_size(px(7.0))
                                    .text_color(muted_fg)
                                    .child("build"),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(3.5))
                            .border_t_1()
                            .border_color(subtle_line)
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().w(px(4.0)).h(px(4.0)).rounded_full().bg(yellow))
                            .child(
                                div()
                                    .text_size(px(6.5))
                                    .text_color(muted_fg)
                                    .child("1 alert"),
                            ),
                    ),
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
            tokens.active_bg
        } else {
            tokens.hover_bg.opacity(0.28)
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
            tokens.active_bg
        } else {
            tokens.hover_bg.opacity(0.24)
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
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(20.0))
                        .px(px(8.0))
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
            Some("Switch instantly between all eight window chrome styles (⌃⌘L)."),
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
                    let make_row = |modes: [LayoutMode; 4], cx: &mut Context<ShellView>| {
                        div()
                            .w_full()
                            .flex()
                            .items_stretch()
                            .gap(px(8.0))
                            .children(modes.into_iter().map(|mode| {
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
                                        preview_bg,
                                        chrome,
                                        accent,
                                        if selected {
                                            accent.opacity(0.55)
                                        } else {
                                            tokens.border_strong
                                        },
                                        76.0,
                                        46.0,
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
                    };
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(make_row(
                            [
                                LayoutMode::Rail,
                                LayoutMode::Float,
                                LayoutMode::Studio,
                                LayoutMode::Dock,
                            ],
                            cx,
                        ))
                        .child(make_row(
                            [
                                LayoutMode::Zen,
                                LayoutMode::Deck,
                                LayoutMode::Focus,
                                LayoutMode::Edge,
                            ],
                            cx,
                        ))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(settings.layout.description()),
                        )
                })
                .child(setting_row(
                    "Material",
                    Some("Native macOS translucent glass blur, clear alpha, or solid surface."),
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
            Some("Complete visual workspaces previewing exact layout, chrome, material, and palette."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .children(preset_rows)
                .into_any_element(),
        ))
        .child(section_block(
            "Color schemes",
            Some("26 true-to-palette themes with distinct surface chrome and signature accents."),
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
            Some("Fine-tune glass translucency, surface contrast, corners, and pane spacing."),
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
            Some("Real-time color post-processing applied across terminal output and UI chrome."),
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
    label: &'static str,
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
        .child(label)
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

fn stepper_control(
    id_prefix: &'static str,
    value_label: String,
    can_dec: bool,
    can_inc: bool,
    on_dec: impl Fn(&mut ShellView, &mut Context<ShellView>) + 'static,
    on_inc: impl Fn(&mut ShellView, &mut Context<ShellView>) + 'static,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    div()
        .h(px(28.0))
        .rounded(px(8.0))
        .bg(tokens.hover_bg.opacity(0.60))
        .border_1()
        .border_color(tokens.border_subtle)
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-dec")))
                .when(can_dec, |d| d.cursor_pointer().hover(move |s| s.bg(hover_bg)))
                .w(px(28.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(if can_dec {
                    tokens.text
                } else {
                    tokens.text_faint.opacity(0.45)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if can_dec {
                        on_dec(this, cx);
                    }
                }))
                .child("−"),
        )
        .child(
            div()
                .min_w(px(52.0))
                .px(px(8.0))
                .h_full()
                .border_l_1()
                .border_r_1()
                .border_color(tokens.border_subtle.opacity(0.65))
                .flex()
                .items_center()
                .justify_center()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child(value_label),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-inc")))
                .when(can_inc, |d| d.cursor_pointer().hover(move |s| s.bg(hover_bg)))
                .w(px(28.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(if can_inc {
                    tokens.text
                } else {
                    tokens.text_faint.opacity(0.45)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if can_inc {
                        on_inc(this, cx);
                    }
                }))
                .child("+"),
        )
        .into_any_element()
}

fn render_agent_appearance_preview(
    settings: &AppSettings,
    tokens: &crate::theme::ThemeTokens,
) -> AnyElement {
    let is_dark = tokens.is_dark;
    let base_bg = match settings.agent_backdrop_style {
        AgentBackdropStyle::TealSkyGlow => {
            mix_hsla(tokens.term_bg, tokens.accent, if is_dark { 0.16 } else { 0.10 })
        }
        AgentBackdropStyle::SoftHorizon => {
            mix_hsla(tokens.term_bg, tokens.accent, if is_dark { 0.08 } else { 0.05 })
        }
        AgentBackdropStyle::MinimalGlass => tokens.term_bg.opacity(0.85),
    };
    let is_spine = settings.agent_chat_style == AgentChatStyle::Spine;
    let is_console = settings.agent_chat_style == AgentChatStyle::Console;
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
    let docked = settings.agent_composer_shape == AgentComposerShape::DockedFlat;
    let framed_tools = settings.agent_tool_display == AgentToolDisplay::DetailedCards;

    div()
        .w_full()
        .rounded(px(12.0))
        .bg(base_bg)
        .border_1()
        .border_color(tokens.border_strong)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Mini agent header bar
        .child(
            div()
                .h(px(28.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Icon::new(IconName::Cpu)
                                .size(px(11.5))
                                .text_color(rgb_hex(0x8AC5BD)),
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
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(9.8))
                        .text_color(tokens.text_faint)
                        .child(format!(
                            "{} · {} · {:.1}px",
                            settings.agent_chat_style.label(),
                            settings.agent_backdrop_style.label(),
                            settings.agent_font_size
                        )),
                ),
        )
        // Mini transcript area
        .child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .when(is_console, |d| d.font_family(tokens.ui_mono.clone()))
                .child(
                    div()
                        .w_full()
                        .max_w(inner_max_w)
                        .mx_auto()
                        .flex()
                        .flex_col()
                        .gap(px(gap_px))
                        // User prompt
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
                                        .child("Refactor model picker & icons"),
                                )
                                .into_any_element(),
                            AgentUserBubbleStyle::EditorialLeft => div()
                                .w_full()
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(Hsla::white().opacity(if is_dark { 0.06 } else { 0.45 }))
                                .border_l_2()
                                .border_color(rgb_hex(0x8AC5BD))
                                .text_size(px(font_sz))
                                .text_color(tokens.text)
                                .child("Refactor model picker & icons")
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
                                        .text_color(rgb_hex(0x8AC5BD)),
                                )
                                .child("Refactor model picker & icons")
                                .into_any_element(),
                        })
                        // Work row (folded or detailed)
                        .child(
                            div()
                                .when(is_spine, |d| {
                                    d.pl(px(12.0))
                                        .border_l_2()
                                        .border_color(rgb_hex(0x8AC5BD).opacity(0.45))
                                })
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
                                .child(
                                    Icon::new(IconName::Brain)
                                        .size(px(11.0))
                                        .text_color(rgb_hex(0xD4A263)),
                                )
                                .child(
                                    Icon::new(IconName::FileText)
                                        .size(px(11.0))
                                        .text_color(rgb_hex(0x8AC5BD)),
                                )
                                .child(
                                    Icon::new(IconName::SquareTerminal)
                                        .size(px(11.0))
                                        .text_color(rgb_hex(0x8AC5BD)),
                                )
                                .child(if settings.agent_fold_work {
                                    "Worked for 12.4s · +3"
                                } else {
                                    "Read agent_pane.rs · 24ms"
                                }),
                        )
                        // Assistant reply snippet
                        .child(
                            div()
                                .when(is_spine, |d| {
                                    d.pl(px(12.0))
                                        .border_l_2()
                                        .border_color(rgb_hex(0x5EB878).opacity(0.55))
                                })
                                .text_size(px(font_sz))
                                .text_color(tokens.text)
                                .child("Updated the model & provider selector with colored badges and zero scroll-yank."),
                        )
                        // Mini Context Line
                        .when(settings.agent_show_context_line, |el| {
                            el.child(
                                div()
                                    .pt(px(2.0))
                                    .w_full()
                                    .h(px(2.5))
                                    .rounded_full()
                                    .bg(Hsla::white().opacity(0.10))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui_kit::relative(0.32))
                                            .rounded_full()
                                            .bg(rgb_hex(0x8AC5BD)),
                                    ),
                            )
                        })
                        // Mini Composer silhouette
                        .child(
                            div()
                                .w_full()
                                .px(px(10.0))
                                .py(px(6.5))
                                .rounded(px(if docked { 6.0 } else { 11.0 }))
                                .bg(if is_dark {
                                    rgb_hex(0x16181B).opacity(0.90)
                                } else {
                                    Hsla::white().opacity(0.92)
                                })
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .when(settings.agent_show_provider_icon, |p| {
                                            p.child(
                                                div()
                                                    .w(px(16.0))
                                                    .h(px(16.0))
                                                    .rounded_full()
                                                    .bg(rgb_hex(0x38BDF8).opacity(0.20))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(render_provider_svg(
                                                        "google",
                                                        10.0,
                                                        rgb_hex(0x38BDF8),
                                                    )),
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
                                        ),
                                )
                                .child(
                                    div()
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
                                        ),
                                ),
                        ),
                ),
        )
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
    let omp = &shell.omp_live_config;
    let infra = &shell.isolation_infra;
    let omp_bin = resolve_omp_binary(settings.agent_omp_binary.as_deref());
    let omp_ok = omp_bin.is_some();
    let active_tab = shell.agent_settings_tab;

    let cwd = shell.workspace.focused_cwd();
    let mut mcp_servers = discover_mcp_servers(
        Some(&cwd),
        &settings.agent_custom_mcp_servers,
        &settings.agent_disabled_mcp_servers,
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
                .bg(tokens.hover_bg.opacity(0.45))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(2.0))
                .children(AgentSettingsTab::ALL.iter().copied().map(|tab| {
                    let selected = tab == active_tab;
                    let active_bg = tokens.active_bg;
                    let hover_bg = tokens.hover_bg;
                    div()
                        .id(SharedString::from(format!("agent-subtab-{}", tab.label())))
                        .cursor_pointer()
                        .h(px(27.0))
                        .px(px(10.0))
                        .rounded(px(6.5))
                        .when(selected, |d| d.bg(active_bg))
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
                                    rgb_hex(0x8AC5BD)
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
                        .bg(if omp_ok {
                            kt.success.opacity(0.14)
                        } else {
                            kt.warning.opacity(0.16)
                        })
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if omp_ok { kt.success } else { kt.warning })
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(if omp_ok { kt.success } else { kt.warning }),
                        )
                        .child(if omp_ok {
                            format!("OMP · {enabled_mcp} MCP")
                        } else {
                            "OMP not found".to_string()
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_agent_config_async(cx);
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
                                "Agent",
                                Some("What agent blocks (⇧⌘A) and typing `omp` run."),
                                tokens,
                                segmented_control(
                                    "agent-interface-mode",
                                    [
                                        (
                                            "Visual Agent (ACP)",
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
                            .child(setting_row(
                                "Chat style",
                                Some("How omp's conversation reads: Reader in a centered column, Spine as a timeline of steps, Console in omp's own terminal look."),
                                tokens,
                                segmented_control(
                                    "agent-chat-style",
                                    [
                                        ("Reader", settings.agent_chat_style == AgentChatStyle::Reader),
                                        ("Spine", settings.agent_chat_style == AgentChatStyle::Spine),
                                        ("Console", settings.agent_chat_style == AgentChatStyle::Console),
                                    ],
                                    |this, idx, cx| {
                                        let st = match idx {
                                            0 => AgentChatStyle::Reader,
                                            1 => AgentChatStyle::Spine,
                                            _ => AgentChatStyle::Console,
                                        };
                                        this.mutate_settings(|s| s.agent_chat_style = st, cx);
                                    },
                                    tokens,
                                    cx,
                                ),
                            ))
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
                            .child(setting_row(
                                "Thought lines",
                                Some("How many lines a folded thinking step shows before it's cut off."),
                                tokens,
                                stepper_control(
                                    "agent-thought-lines",
                                    format!("{}", settings.agent_thought_lines),
                                    settings.agent_thought_lines > 1,
                                    settings.agent_thought_lines < 12,
                                    |this, cx| {
                                        this.mutate_settings(
                                            |s| {
                                                s.agent_thought_lines =
                                                    s.agent_thought_lines.saturating_sub(1).max(1)
                                            },
                                            cx,
                                        );
                                    },
                                    |this, cx| {
                                        this.mutate_settings(
                                            |s| {
                                                s.agent_thought_lines =
                                                    (s.agent_thought_lines + 1).min(12)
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
                                "Visible chats",
                                Some("How many recent user chats stay rendered in long conversations; earlier chats collapse above to keep scrolling smooth."),
                                tokens,
                                stepper_control(
                                    "agent-visible-turns",
                                    format!("{}", settings.agent_visible_turns),
                                    settings.agent_visible_turns > 2,
                                    settings.agent_visible_turns < 100,
                                    |this, cx| {
                                        this.mutate_settings(
                                            |s| {
                                                let step = if s.agent_visible_turns > 20 { 5 } else { 2 };
                                                s.agent_visible_turns =
                                                    s.agent_visible_turns.saturating_sub(step).max(2)
                                            },
                                            cx,
                                        );
                                    },
                                    |this, cx| {
                                        this.mutate_settings(
                                            |s| {
                                                let step = if s.agent_visible_turns >= 20 { 5 } else { 2 };
                                                s.agent_visible_turns =
                                                    (s.agent_visible_turns + step).min(100)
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
            .child(render_agent_appearance_preview(settings, tokens))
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
                        Some("Animated pixelated sky & horizon canvas painted over macOS Liquid Glass."),
                        tokens,
                        segmented_control(
                            "agent-backdrop-style",
                            [
                                (
                                    "Pixelated Glow",
                                    settings.agent_backdrop_style == AgentBackdropStyle::TealSkyGlow,
                                ),
                                (
                                    "Soft Pixels",
                                    settings.agent_backdrop_style == AgentBackdropStyle::SoftHorizon,
                                ),
                                (
                                    "Minimal Glass",
                                    settings.agent_backdrop_style
                                        == AgentBackdropStyle::MinimalGlass,
                                ),
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentBackdropStyle::TealSkyGlow,
                                    1 => AgentBackdropStyle::SoftHorizon,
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
                        Some("Empty-state wordmark above the composer over the animated pixel field."),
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
                Some("Customize transcript width, reading rhythm, user prompt framing, and tool/diff cards."),
                tokens,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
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
                        "Transcript font size",
                        Some("Base reading size for Agent messages and prompts (11.5–16.5px)."),
                        tokens,
                        stepper_control(
                            "agent-font-size",
                            format!("{:.1}px", settings.agent_font_size),
                            settings.agent_font_size > 11.6,
                            settings.agent_font_size < 16.4,
                            |this, cx| {
                                this.mutate_settings(
                                    |s| s.agent_font_size = (s.agent_font_size - 0.5).clamp(11.5, 16.5),
                                    cx,
                                );
                            },
                            |this, cx| {
                                this.mutate_settings(
                                    |s| s.agent_font_size = (s.agent_font_size + 0.5).clamp(11.5, 16.5),
                                    cx,
                                );
                            },
                            tokens,
                            cx,
                        ),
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
                            ],
                            |this, idx, cx| {
                                let st = match idx {
                                    0 => AgentUserBubbleStyle::RightPill,
                                    1 => AgentUserBubbleStyle::EditorialLeft,
                                    _ => AgentUserBubbleStyle::MinimalText,
                                };
                                this.mutate_settings(|s| s.agent_user_bubble_style = st, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Composer shape",
                        Some("Floating elevated glass capsule vs flat architectural docked bar."),
                        tokens,
                        segmented_control(
                            "agent-composer-shape",
                            [
                                (
                                    "Floating Card",
                                    settings.agent_composer_shape == AgentComposerShape::FloatingCard,
                                ),
                                (
                                    "Docked Bar",
                                    settings.agent_composer_shape == AgentComposerShape::DockedFlat,
                                ),
                            ],
                            |this, idx, cx| {
                                let sh = if idx == 0 {
                                    AgentComposerShape::FloatingCard
                                } else {
                                    AgentComposerShape::DockedFlat
                                };
                                this.mutate_settings(|s| s.agent_composer_shape = sh, cx);
                            },
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Completed tool calls",
                        Some("Render completed tools as quiet borderless rows or subtle framed cards."),
                        tokens,
                        segmented_control(
                            "agent-tool-display",
                            [
                                (
                                    "Compact Rows",
                                    settings.agent_tool_display == AgentToolDisplay::CompactRows,
                                ),
                                (
                                    "Framed Cards",
                                    settings.agent_tool_display == AgentToolDisplay::DetailedCards,
                                ),
                            ],
                            |this, idx, cx| {
                                let td = if idx == 0 {
                                    AgentToolDisplay::CompactRows
                                } else {
                                    AgentToolDisplay::DetailedCards
                                };
                                this.mutate_settings(|s| s.agent_tool_display = td, cx);
                            },
                            tokens,
                            cx,
                        ),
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
                            let (effort_fg, effort_bg) = thinking_effort_colors(active_lvl);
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
                                            0.0,
                                            tokens.is_dark,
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
                                            let (fg, _) = thinking_effort_colors(lvl);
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
                            Some("How messages sent with Enter during streaming are delivered to OMP."),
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
                            Some("How queued ⌥Enter follow-up prompts run after the active turn completes."),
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
                            "Repository prewalk",
                            "Warm repository structure index before the first prompt turn.",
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
                                                let (_, _, _, col) = infer_provider_meta(model);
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
                                                                model, 11.0, col,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .child(role.clone()),
                                                    )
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
                "OMP Compaction & Context Window",
                Some("Managed directly in ~/.omp/agent/config.yml — controls when OMP summarizes older turns, reserves output tokens, and retries transient failures."),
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
                    .child(setting_row(
                        "Compaction trigger threshold",
                        Some("Context window percentage at which OMP starts auto-compacting (`compaction.thresholdPercent`)."),
                        tokens,
                        omp_pill_group(
                            "omp-compact-pct",
                            "compaction.thresholdPercent",
                            "Compaction threshold",
                            &omp.compaction_threshold_percent.to_string(),
                            &[
                                ("30", "30%"),
                                ("40", "40%"),
                                ("55", "55%"),
                                ("70", "70%"),
                                ("85", "85%"),
                            ],
                            omp_ok,
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Reserve output tokens",
                        Some("Headroom reserved for the model's response & tool calls (`compaction.reserveTokens`)."),
                        tokens,
                        omp_pill_group(
                            "omp-compact-reserve",
                            "compaction.reserveTokens",
                            "Reserve tokens",
                            &omp.compaction_reserve_tokens.to_string(),
                            &[
                                ("8192", "8k"),
                                ("16384", "16k"),
                                ("24576", "24k"),
                                ("32768", "32k"),
                                ("65536", "64k"),
                            ],
                            omp_ok,
                            tokens,
                            cx,
                        ),
                    ))
                    .child(card_divider(tokens))
                    .child(setting_row(
                        "Keep recent history tokens",
                        Some("Recent turns kept verbatim during compaction (`compaction.keepRecentTokens`)."),
                        tokens,
                        omp_pill_group(
                            "omp-compact-keep",
                            "compaction.keepRecentTokens",
                            "Keep recent tokens",
                            &omp.compaction_keep_recent_tokens.to_string(),
                            &[
                                ("10000", "10k"),
                                ("20000", "20k"),
                                ("32768", "32k"),
                                ("49152", "48k"),
                            ],
                            omp_ok,
                            tokens,
                            cx,
                        ),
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
                    .child(card_divider(tokens))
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
                    .child(setting_row(
                        "Max retries",
                        Some("Maximum automatic retry attempts before surfacing an error."),
                        tokens,
                        omp_pill_group(
                            "omp-retry-max",
                            "retry.maxRetries",
                            "Max retries",
                            &omp.retry_max_retries.to_string(),
                            &[("0", "0"), ("2", "2"), ("3", "3"), ("5", "5"), ("8", "8")],
                            omp_ok,
                            tokens,
                            cx,
                        ),
                    ))
                    .into_any_element(),
            ))
            .into_any_element(),

        // ── TAB 5: OMP Tools, Subagents + LayerFS & Ephemeral Sandbox ────
        AgentSettingsTab::Isolation => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(section_block(
                "Workspace Isolation — LayerFS & Ephemeral Sandbox",
                Some("Run OMP sessions on copy-on-write branched host mounts with Ephemeral-AI-Lab/layerfs and isolated sandboxes via Ephemeral-AI-Lab/ephemeral-sandbox."),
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
                            .flex()
                            .gap(px(4.0))
                            .children(["termemu", "agents", "dev"].into_iter().map(|store| {
                                let active =
                                    settings.agent_layerfs_store.eq_ignore_ascii_case(store);
                                pill_button(
                                    SharedString::from(format!("lfs-store-{store}")),
                                    store,
                                    active,
                                    tokens,
                                    cx.listener(move |this, _, _, cx| {
                                        this.mutate_settings(
                                            |s| s.agent_layerfs_store = store.to_string(),
                                            cx,
                                        );
                                    }),
                                )
                            }))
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
                        "Sync live task checklists to the Agent composer ring.",
                        omp.todo_enabled,
                        "todo.enabled",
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
                    .child(setting_row(
                        "Subagent concurrency",
                        Some("Maximum parallel OMP subagent workers (scout, reviewer, task)."),
                        tokens,
                        omp_pill_group(
                            "omp-task-conc",
                            "task.maxConcurrency",
                            "Subagent concurrency",
                            &omp.task_max_concurrency.to_string(),
                            &[("4", "4"), ("8", "8"), ("16", "16"), ("32", "32")],
                            omp_ok,
                            tokens,
                            cx,
                        ),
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
            Some(
                "Receive structured alerts when coding agents need permission, ask a question, finish a turn, or hit an error.",
            ),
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
                                        .child(
                                            "OSC 9, OSC 777, Kitty OSC 99, OSC 9;4 progress, and BEL · works out of the box for OMP, Pi, OpenCode, Claude, Codex, and Gemini.",
                                        ),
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
            Some("Control floating in-app cards, native macOS notifications, and audio cues."),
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
        ("Chat style (Reader, Spine, Console), Fold work, Fold thinking, Thought lines, Visible chats & Context line", "Agent", SettingsCategory::Agent),
        ("Agent Appearance (Backdrop, Welcome hero, Transcript width, Density, Font size, User bubble, Composer shape)", "Agent", SettingsCategory::Agent),
        ("Models & Providers (Google, Anthropic, OpenAI, Fireworks tiers, Prompt cache, WebSockets, Model roles)", "Agent", SettingsCategory::Agent),
        ("OMP compaction windows (threshold %, reserve tokens, keep recent, mid-turn, extended context)", "Agent", SettingsCategory::Agent),
        ("OMP tools, LSP diagnostics, memory backend, subagents, LayerFS & Ephemeral Sandbox isolation", "Agent", SettingsCategory::Agent),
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

    let theme_hits: Vec<&'static ThemePack> = THEME_PACKS
        .iter()
        .filter(|p| p.name.to_lowercase().contains(query) || p.subtitle.to_lowercase().contains(query))
        .collect();

    if hits.is_empty() && theme_hits.is_empty() {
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
    let _ = shell;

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
