use crate::actions::KEYBINDING_DOCS;
use crate::motion::{fade_transition, modal_spring, nav_spring, spring_f32, transition_f32};
use crate::shell::{ShellView, UpdateState};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, DesignSchema, THEME_PACKS, ThemeCategory, ThemePack,
    modal_shadows, px, rgb_hex, theme_pack_by_id,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div,
};
use term_core::{
    AppSettings, AppearanceMode, BellBehavior, CloseOnExit, ColorAdjustments, CursorStyleSetting,
    LayoutMode, UiDensity, WindowMaterial, default_settings_path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Terminal,
    FilesAndViewer,
    Keyboard,
    Sessions,
}

impl SettingsCategory {
    pub const ALL: &[Self] = &[
        Self::Appearance,
        Self::Terminal,
        Self::FilesAndViewer,
        Self::Keyboard,
        Self::Sessions,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Terminal => 1,
            Self::FilesAndViewer => 2,
            Self::Keyboard => 3,
            Self::Sessions => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::FilesAndViewer => "Files & viewer",
            Self::Keyboard => "Keyboard",
            Self::Sessions => "Sessions",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Layout, material, color schemes, and live color calibration.",
            Self::Terminal => "Font metrics, cursor style, bell behavior, and scrollback.",
            Self::FilesAndViewer => "Explorer visibility and source viewer presentation.",
            Self::Keyboard => "Global and terminal shortcuts across all four layouts.",
            Self::Sessions => "Configuration storage, persistence, and defaults.",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::Terminal,
            Self::FilesAndViewer => IconName::FileCode,
            Self::Keyboard => IconName::Keyboard,
            Self::Sessions => IconName::Layers,
        }
    }

    pub fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Appearance => "⌘1",
            Self::Terminal => "⌘2",
            Self::FilesAndViewer => "⌘3",
            Self::Keyboard => "⌘4",
            Self::Sessions => "⌘5",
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
    pub search_input: Entity<InputState>,
    pub window_opacity: Entity<SliderState>,
    pub pane_opacity: Entity<SliderState>,
    pub unfocused_opacity: Entity<SliderState>,
    pub pane_radius: Entity<SliderState>,
    pub pane_padding: Entity<SliderState>,
    pub brightness: Entity<SliderState>,
    pub contrast: Entity<SliderState>,
    pub gamma: Entity<SliderState>,
    pub saturation: Entity<SliderState>,
    pub vibrance: Entity<SliderState>,
    pub warmth: Entity<SliderState>,
    pub font_size: Entity<SliderState>,
    pub line_height: Entity<SliderState>,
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

impl SettingsControls {
    pub fn new(initial: &AppSettings, window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search settings…"));

        let window_opacity = make_slider(0.25, 1.0, 0.01, initial.window_opacity, cx);
        let pane_opacity = make_slider(0.25, 1.0, 0.01, initial.pane_opacity, cx);
        let unfocused_opacity = make_slider(0.55, 1.0, 0.01, initial.unfocused_pane_opacity, cx);
        let pane_radius = make_slider(0.0, 20.0, 1.0, initial.pane_radius, cx);
        let pane_padding = make_slider(4.0, 24.0, 1.0, initial.pane_padding, cx);
        let brightness = make_slider(-0.20, 0.20, 0.01, initial.color_adjustments.brightness, cx);
        let contrast = make_slider(-0.20, 0.30, 0.01, initial.color_adjustments.contrast, cx);
        let gamma = make_slider(0.80, 1.25, 0.01, initial.color_adjustments.gamma, cx);
        let saturation = make_slider(-0.40, 0.40, 0.01, initial.color_adjustments.saturation, cx);
        let vibrance = make_slider(-0.30, 0.40, 0.01, initial.color_adjustments.vibrance, cx);
        let warmth = make_slider(-0.30, 0.30, 0.01, initial.color_adjustments.warmth, cx);
        let font_size = make_slider(10.0, 22.0, 0.5, initial.font_size, cx);
        let line_height = make_slider(1.05, 1.70, 0.02, initial.line_height_multiplier, cx);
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
        bind_slider!(pane_radius, |s: &mut AppSettings, v| s.pane_radius = v);
        bind_slider!(pane_padding, |s: &mut AppSettings, v| s.pane_padding = v);
        bind_slider!(brightness, |s: &mut AppSettings, v| s.color_adjustments.brightness = v);
        bind_slider!(contrast, |s: &mut AppSettings, v| s.color_adjustments.contrast = v);
        bind_slider!(gamma, |s: &mut AppSettings, v| s.color_adjustments.gamma = v);
        bind_slider!(saturation, |s: &mut AppSettings, v| s.color_adjustments.saturation = v);
        bind_slider!(vibrance, |s: &mut AppSettings, v| s.color_adjustments.vibrance = v);
        bind_slider!(warmth, |s: &mut AppSettings, v| s.color_adjustments.warmth = v);
        bind_slider!(font_size, |s: &mut AppSettings, v| s.font_size = v);
        bind_slider!(line_height, |s: &mut AppSettings, v| s.line_height_multiplier = v);
        bind_slider!(viewer_font_size, |s: &mut AppSettings, v| s.viewer_font_size = v);
        bind_slider!(app_zoom, |s: &mut AppSettings, v| s.app_zoom = v);

        Self {
            search_input,
            window_opacity,
            pane_opacity,
            unfocused_opacity,
            pane_radius,
            pane_padding,
            brightness,
            contrast,
            gamma,
            saturation,
            vibrance,
            warmth,
            font_size,
            line_height,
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
        set_val!(self.window_opacity, settings.window_opacity);
        set_val!(self.pane_opacity, settings.pane_opacity);
        set_val!(self.unfocused_opacity, settings.unfocused_pane_opacity);
        set_val!(self.pane_radius, settings.pane_radius);
        set_val!(self.pane_padding, settings.pane_padding);
        set_val!(self.brightness, settings.color_adjustments.brightness);
        set_val!(self.contrast, settings.color_adjustments.contrast);
        set_val!(self.gamma, settings.color_adjustments.gamma);
        set_val!(self.saturation, settings.color_adjustments.saturation);
        set_val!(self.vibrance, settings.color_adjustments.vibrance);
        set_val!(self.warmth, settings.color_adjustments.warmth);
        set_val!(self.font_size, settings.font_size);
        set_val!(self.line_height, settings.line_height_multiplier);
        set_val!(self.viewer_font_size, settings.viewer_font_size);
        set_val!(self.app_zoom, settings.app_zoom);
        self.syncing = false;
    }
}

/// Renders the redesigned, animated Settings overlay with:
/// - Critically-damped open/close glide + backdrop dim via `gpui_kit::base::spring`
/// - Smooth Preview Peek fade so live edits are visible on the terminal underneath
/// - Sliding sidebar active pill indicator via `nav_spring()`
/// - Flat, calm hairline-grouped sections using real `gpui_kit::component` controls
pub fn render_settings_modal(
    shell: &ShellView,
    is_open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let settings = cx.global::<AppThemeState>().settings.clone();
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);

    // 1. Open/close spring (keeps overlay mounted during exit glide until settled near 0).
    let open_t = spring_f32(
        "settings-modal-open",
        if is_open { 1.0 } else { 0.0 },
        modal_spring(),
        window,
        cx,
    );
    if !is_open && open_t <= 0.015 {
        return None;
    }

    // 2. Preview Peek spring (fades modal back so live terminal shows through cleanly).
    let peek_t = spring_f32(
        "settings-modal-peek",
        if shell.settings_preview_peek { 1.0 } else { 0.0 },
        modal_spring(),
        window,
        cx,
    );

    // 3. Sliding sidebar active indicator offset (matches 30px row + 2px gap = 32px pitch).
    let active_idx = shell.settings_category.index() as f32;
    let nav_y = spring_f32(
        "settings-nav-pill-y",
        active_idx * 32.0,
        nav_spring(),
        window,
        cx,
    );

    // 4. Subtle crossfade on category switches (keyed by category + switch).
    let page_key = SharedString::from(format!("settings-page-{}", shell.settings_category.index()));
    let page_fade = transition_f32(page_key, 1.0, fade_transition(170), window, cx);

    let is_dock = settings.layout == LayoutMode::Dock;
    let backdrop_alpha = ((if is_dark { 0.46 } else { 0.22 }) * open_t * (1.0 - peek_t)).clamp(0.0, 0.55);
    let card_opacity = (open_t * (1.0 - 0.88 * peek_t)).clamp(0.0, 1.0);
    let card_offset_y = (1.0 - open_t) * (if is_dock { 54.0 } else { 16.0 }) + peek_t * 6.0;

    let query = shell.settings_search_query.trim().to_lowercase();
    let is_searching = !query.is_empty();
    let active_cat = shell.settings_category;
    let peeking = shell.settings_preview_peek;

    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let border_subtle = tokens.border_subtle;

    let nav_group = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .when(!is_searching, |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(nav_y))
                    .left_0()
                    .right_0()
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .bg(active_bg),
            )
        })
        .children(SettingsCategory::ALL.iter().copied().map(|cat| {
            let selected = !is_searching && active_cat == cat;
            div()
                .id(SharedString::from(format!("settings-nav-{}", cat.index())))
                .relative()
                .h(px(30.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings_category = cat;
                    this.settings_search_query.clear();
                    this.settings_controls.search_input.update(cx, |inp, cx| {
                        inp.set_value("", window, cx);
                    });
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(cat.icon())
                                .size(px(13.5))
                                .text_color(if selected {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                }),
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
                        .text_color(tokens.text_faint.opacity(if selected { 0.8 } else { 0.45 }))
                        .child(cat.shortcut_hint()),
                )
        }));

    let sidebar = div()
        .w(px(210.0))
        .h_full()
        .flex_none()
        .bg(if is_dark {
            kt.sidebar.opacity(0.76)
        } else {
            kt.sidebar.opacity(0.92)
        })
        .border_r_1()
        .border_color(border_subtle)
        .p(px(12.0))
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
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child("Settings"),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child("⌘,"),
                ),
        )
        .child(
            Input::new(&shell.settings_controls.search_input)
                .small()
                .cleanable(true)
                .prefix(
                    Icon::new(IconName::Search)
                        .size(px(12.5))
                        .text_color(tokens.text_faint),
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
                        .h(px(28.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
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
                        .h(px(28.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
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
        .h(px(58.0))
        .px(px(26.0))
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
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(15.5))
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
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_none()
                .child(
                    Button::new("settings-peek-btn")
                        .when(peeking, |b| b.primary())
                        .when(!peeking, |b| b.ghost())
                        .xsmall()
                        .icon(if peeking { IconName::EyeOff } else { IconName::Eye })
                        .label(if peeking { "Done" } else { "Preview" })
                        .tooltip("Fade Settings to inspect live terminal behind")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_preview_peek = !this.settings_preview_peek;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("settings-close-btn")
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip("Close Settings (Esc)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_overlays(window, cx);
                        })),
                ),
        );

    let page_body: AnyElement = if is_searching {
        render_search_results_page(&query, shell, &settings, &tokens, cx)
    } else {
        match active_cat {
            SettingsCategory::Appearance => {
                render_appearance_page(shell, &settings, &tokens, cx)
            }
            SettingsCategory::Terminal => render_terminal_page(shell, &settings, &tokens, cx),
            SettingsCategory::FilesAndViewer => render_files_page(shell, &settings, &tokens, cx),
            SettingsCategory::Keyboard => render_keyboard_page(&tokens),
            SettingsCategory::Sessions => render_sessions_page(shell, &settings, &tokens, cx),
        }
    };

    let content_scroll = div()
        .id("settings-content-scroll")
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px(px(26.0))
        .py(px(20.0))
        .child(
            div()
                .relative()
                .top(px((1.0 - page_fade) * 6.0))
                .opacity(page_fade.clamp(0.0, 1.0))
                .w_full()
                .pb(px(16.0))
                .child(page_body),
        );

    let main_col = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(header)
        .child(content_scroll);

    let modal_surface = div()
        .id("settings-modal-surface")
        .relative()
        .top(px(card_offset_y))
        .w(px(900.0))
        .max_w(gpui_kit::relative(0.92))
        .h(px(640.0))
        .max_h(gpui_kit::relative(0.86))
        .opacity(card_opacity)
        .rounded(px(12.0))
        .bg(tokens.surface_dialog)
        .border_1()
        .border_color(tokens.border_strong)
        .shadow(modal_shadows())
        .overflow_hidden()
        .flex()
        .flex_row()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(sidebar)
        .child(main_col);

    // Floating exit-peek chip when previewing the live terminal behind Settings.
    let peek_chip = peek_t > 0.25;

    Some(
        div()
            .id("settings-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(px(if is_dock { 46.0 } else { 0.0 }))
            .overflow_hidden()
            .bg(gpui_kit::Hsla::black().opacity(backdrop_alpha))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.settings_preview_peek {
                        this.settings_preview_peek = false;
                        cx.notify();
                    } else {
                        this.close_overlays(window, cx);
                    }
                }),
            )
            .child(modal_surface)
            .when(peek_chip, |el| {
                el.child(
                    div()
                        .id("settings-peek-banner")
                        .absolute()
                        .bottom(px(22.0))
                        .px(px(14.0))
                        .h(px(34.0))
                        .rounded_full()
                        .bg(tokens.pill_bg)
                        .border_1()
                        .border_color(tokens.pill_border)
                        .shadow(modal_shadows())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Icon::new(IconName::Eye)
                                .size(px(13.0))
                                .text_color(tokens.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("Previewing live terminal — click anywhere to return"),
                        ),
                )
            })
            .into_any_element(),
    )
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
        .gap(px(10.0))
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
                        .child(title),
                )
                .when_some(subtitle, |el, sub| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens.text_muted)
                            .child(sub),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .border_t_1()
                .border_color(tokens.border_subtle)
                .pt(px(10.0))
                .child(body),
        )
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

fn render_schema_card(
    schema: &'static DesignSchema,
    active: bool,
    tokens: &crate::theme::ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let pack = theme_pack_by_id(schema.theme_id);
    let preview_bg = rgb_hex(pack.term_bg);
    let accent = rgb_hex(pack.selection_rgb);
    let chrome = if matches!(schema.appearance, AppearanceMode::Dark) {
        gpui_kit::Hsla::white().opacity(0.14)
    } else {
        gpui_kit::Hsla::black().opacity(0.14)
    };
    let hover_bg = tokens.hover_bg;

    let mini = div()
        .w(px(64.0))
        .h(px(40.0))
        .flex_none()
        .rounded(px(6.0))
        .bg(preview_bg)
        .border_1()
        .border_color(tokens.border_strong)
        .overflow_hidden()
        .p(px(4.0))
        .child(match schema.layout {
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
                .child(div().w(px(32.0)).h(px(6.0)).rounded_full().bg(accent.opacity(0.75)))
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
                .child(div().w(px(34.0)).h(px(7.0)).rounded_full().bg(accent.opacity(0.75))),
        });

    div()
        .id(SharedString::from(format!("schema-card-{}", schema.id)))
        .flex_1()
        .min_w(px(240.0))
        .p(px(10.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(if active {
            tokens.accent.opacity(0.70)
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            tokens.active_bg
        } else {
            gpui_kit::transparent_black()
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .gap(px(10.0))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_design_schema(schema.id, window, cx);
        }))
        .child(mini)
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
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .truncate()
                                .child(schema.name),
                        )
                        .when(active, |el| {
                            el.child(
                                Icon::new(IconName::Check)
                                    .size(px(12.0))
                                    .text_color(tokens.accent),
                            )
                        }),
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
    let bg = rgb_hex(pack.term_bg);
    let fg = rgb_hex(pack.term_fg);
    let sw1 = rgb_hex(pack.ansi[1]);
    let sw2 = rgb_hex(pack.ansi[2]);
    let sw4 = rgb_hex(pack.ansi[4]);
    let sw5 = rgb_hex(pack.ansi[5]);

    div()
        .id(SharedString::from(format!("theme-card-{}", pack.id)))
        .w(px(194.0))
        .p(px(9.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if active {
            tokens.accent.opacity(0.75)
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            tokens.active_bg
        } else {
            gpui_kit::transparent_black()
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.apply_theme_pack(pack.id, cx);
        }))
        .child(
            div()
                .w_full()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .bg(bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(fg)
                        .child("Aa"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.5))
                        .children([sw1, sw2, sw4, sw5].into_iter().map(|c| {
                            div().w(px(7.0)).h(px(7.0)).rounded_full().bg(c)
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .truncate()
                        .child(pack.name),
                )
                .when(active, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(11.0))
                            .text_color(tokens.accent),
                    )
                }),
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

    let schema_rows: Vec<AnyElement> = DESIGN_SCHEMAS
        .chunks(2)
        .map(|pair| {
            div()
                .w_full()
                .flex()
                .gap(px(8.0))
                .children(pair.iter().map(|s| {
                    render_schema_card(s, settings.design_schema_id == s.id, tokens, cx)
                }))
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
            Some("Switch instantly between all four window chrome styles (⌃⌘L)."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(setting_row(
                    "Layout",
                    Some("Rail sidebar, floating island, studio frame, or fixed bottom dock."),
                    tokens,
                    segmented_control(
                        "set-layout",
                        [
                            ("Rail", settings.layout == LayoutMode::Rail),
                            ("Float", settings.layout == LayoutMode::Float),
                            ("Studio", settings.layout == LayoutMode::Studio),
                            ("Dock", settings.layout == LayoutMode::Dock),
                        ],
                        |this, idx, cx| {
                            let mode = match idx {
                                0 => LayoutMode::Rail,
                                1 => LayoutMode::Float,
                                2 => LayoutMode::Studio,
                                _ => LayoutMode::Dock,
                            };
                            this.set_layout_mode(mode, cx);
                        },
                        tokens,
                        cx,
                    ),
                ))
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
                    None,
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
                            this.mutate_settings(|s| s.appearance_mode = m, cx);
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
            "Design schemas",
            Some("One-click presets pairing layout, material, palette, and geometry."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(schema_rows)
                .into_any_element(),
        ))
        .child(section_block(
            "Color schemes",
            Some("26 calibrated palettes across glass, midnight, warm, vivid, and light."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(filter_bar)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .children(filtered_packs.into_iter().map(|p| {
                            render_theme_swatch_card(p, settings.theme_id == p.id, tokens, cx)
                        })),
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
                .gap(px(2.0))
                .child(slider_row(
                    "Window opacity",
                    format!("{:.0}%", settings.window_opacity * 100.0),
                    &c.window_opacity,
                    tokens,
                ))
                .child(slider_row(
                    "Pane opacity",
                    format!("{:.0}%", settings.pane_opacity * 100.0),
                    &c.pane_opacity,
                    tokens,
                ))
                .child(slider_row(
                    "Unfocused opacity",
                    format!("{:.0}%", settings.unfocused_pane_opacity * 100.0),
                    &c.unfocused_opacity,
                    tokens,
                ))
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
                .child(slider_row(
                    "Corner radius",
                    format!("{:.0} px", settings.pane_radius),
                    &c.pane_radius,
                    tokens,
                ))
                .child(slider_row(
                    "Pane padding",
                    format!("{:.0} px", settings.pane_padding),
                    &c.pane_padding,
                    tokens,
                ))
                .child(slider_row(
                    "Interface zoom",
                    format!("{:.0}%", settings.app_zoom * 100.0),
                    &c.app_zoom,
                    tokens,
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
                ))
                .into_any_element(),
        ))
        .child(section_block(
            "Color adjustments",
            Some("Live post-processing applied across the terminal and chrome."),
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(slider_row(
                    "Brightness",
                    format!("{:+.2}", adj.brightness),
                    &c.brightness,
                    tokens,
                ))
                .child(slider_row(
                    "Contrast",
                    format!("{:+.2}", adj.contrast),
                    &c.contrast,
                    tokens,
                ))
                .child(slider_row(
                    "Gamma",
                    format!("{:.2}", adj.gamma),
                    &c.gamma,
                    tokens,
                ))
                .child(slider_row(
                    "Saturation",
                    format!("{:+.2}", adj.saturation),
                    &c.saturation,
                    tokens,
                ))
                .child(slider_row(
                    "Vibrance",
                    format!("{:+.2}", adj.vibrance),
                    &c.vibrance,
                    tokens,
                ))
                .child(slider_row(
                    "Warmth",
                    format!("{:+.2}", adj.warmth),
                    &c.warmth,
                    tokens,
                ))
                .when(!adj.is_default(), |el| {
                    el.child(
                        div()
                            .pt(px(8.0))
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("reset-color-adj")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RotateCcw)
                                    .label("Reset adjustments")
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

fn render_terminal_page(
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
            "Typography",
            None,
            tokens,
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(slider_row(
                    "Font size",
                    format!("{:.1} px", settings.font_size),
                    &c.font_size,
                    tokens,
                ))
                .child(slider_row(
                    "Line height",
                    format!("{:.2}×", settings.line_height_multiplier),
                    &c.line_height,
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
            "Cursor & input",
            None,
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
            "Explorer & viewer",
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
                    "Line numbers",
                    Some("Display line gutters inside the file viewer sheet."),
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
                    "Viewer font size",
                    format!("{:.1} px", settings.viewer_font_size),
                    &c.viewer_font_size,
                    tokens,
                ))
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_keyboard_page(tokens: &crate::theme::ThemeTokens) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .children(KEYBINDING_DOCS.iter().enumerate().map(|(i, doc)| {
            div()
                .w_full()
                .h(px(36.0))
                .when(i > 0, |d| d.border_t_1().border_color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(tokens.text)
                                .child(doc.label),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_faint)
                                .child(doc.group),
                        ),
                )
                .child(Kbd::label(doc.shortcut))
        }))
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

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.0))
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
            "Configuration",
            Some("All layout, theme, and terminal preferences persist automatically."),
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
        ("Workspace layout (Rail, Float, Studio, Dock)", "Appearance", SettingsCategory::Appearance),
        ("Window material (Glass, Clear, Solid)", "Appearance", SettingsCategory::Appearance),
        ("Design schemas & presets", "Appearance", SettingsCategory::Appearance),
        ("Color schemes (26 palettes)", "Appearance", SettingsCategory::Appearance),
        ("Window & pane opacity", "Appearance", SettingsCategory::Appearance),
        ("Rounded panes / seamless hairline", "Appearance", SettingsCategory::Appearance),
        ("Corner radius & padding", "Appearance", SettingsCategory::Appearance),
        ("Color adjustments (Brightness, Contrast, Gamma, Saturation, Vibrance, Warmth)", "Appearance", SettingsCategory::Appearance),
        ("Reduce motion", "Appearance", SettingsCategory::Appearance),
        ("Font size & line height", "Terminal", SettingsCategory::Terminal),
        ("Cursor shape & bell behavior", "Terminal", SettingsCategory::Terminal),
        ("Copy on select & Option as Meta", "Terminal", SettingsCategory::Terminal),
        ("Show hidden files & line numbers", "Files & viewer", SettingsCategory::FilesAndViewer),
        ("Viewer font size", "Files & viewer", SettingsCategory::FilesAndViewer),
        ("Keyboard shortcuts", "Keyboard", SettingsCategory::Keyboard),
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
                                this.settings_category = cat;
                                this.settings_search_query.clear();
                                this.settings_controls.search_input.update(cx, |inp, cx| {
                                    inp.set_value("", window, cx);
                                });
                                cx.notify();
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
            el.child(section_block(
                "Matching color schemes",
                None,
                tokens,
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .children(theme_hits.into_iter().map(|p| {
                        render_theme_swatch_card(p, settings.theme_id == p.id, tokens, cx)
                    }))
                    .into_any_element(),
            ))
        })
        .into_any_element()
}
