use crate::theme::px;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{Theme as BezelTheme, frame_shadows, surface_shadows};
use bezel::ui::scroll;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Axis, BoxShadow, ClickEvent, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, hsla, point, rgb,
};
use std::rc::Rc;
use term_core::agent_surface::{
    MAX_SHELL_CMD_PREVIEW_LINES, MAX_SHELL_OUTPUT_PREVIEW_LINES, MAX_THINKING_MAX_HEIGHT_PX,
    MIN_SHELL_CMD_PREVIEW_LINES, MIN_SHELL_OUTPUT_PREVIEW_LINES, MIN_THINKING_MAX_HEIGHT_PX,
};
use term_core::{
    AgentComposerShape, AgentContextLineMode, AgentDiffStyle, AgentEmptyHeroStyle,
    AgentHeaderStyle, AgentLayoutDensity, AgentModelPickerStyle, AgentMotionMode,
    AgentStatusLinePreset, AgentSurfaceConfig, AgentSurfacePreset, AgentThinkingStyle,
    AgentToolDisplayMode, AgentTranscriptWidth, UserBubbleAlignment, UserBubbleStyle,
};

type SurfaceMutateFn = Rc<dyn Fn(Box<dyn FnOnce(&mut AgentSurfaceConfig)>, &mut Window, &mut App)>;
type DrawerCloseFn = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub const PROSE_SCALE_MIN_PCT: i32 = 85;
pub const PROSE_SCALE_MAX_PCT: i32 = 130;
pub const CODE_SCALE_MIN_PCT: i32 = 85;
pub const CODE_SCALE_MAX_PCT: i32 = 125;
pub const FONT_SCALE_STEP_PCT: i32 = 5;

pub const THINKING_HEIGHT_MIN_PX: u16 = MIN_THINKING_MAX_HEIGHT_PX;
pub const THINKING_HEIGHT_MAX_PX: u16 = MAX_THINKING_MAX_HEIGHT_PX;
pub const THINKING_HEIGHT_STEP_PX: u16 = 40;

pub const SHELL_CMD_LINES_MIN: u16 = MIN_SHELL_CMD_PREVIEW_LINES;
pub const SHELL_CMD_LINES_MAX: u16 = MAX_SHELL_CMD_PREVIEW_LINES;

pub const SHELL_OUTPUT_LINES_MIN: u16 = MIN_SHELL_OUTPUT_PREVIEW_LINES;
pub const SHELL_OUTPUT_LINES_MAX: u16 = MAX_SHELL_OUTPUT_PREVIEW_LINES;

pub const DARK_SURFACE_THEMES: &[(&str, &str, u32)] = &[
    ("titanium", "Titanium", 0x16171a),
    ("charcoal", "Charcoal", 0x171614),
    ("tokyo-night", "Tokyo Night", 0x1a1b26),
    ("catppuccin-mocha", "Catppuccin", 0x1e1e2e),
    ("rose-pine", "Rosé Pine", 0x191724),
    ("nord", "Nord", 0x2e3440),
    ("gruvbox-dark", "Gruvbox", 0x282828),
    ("dracula", "Dracula", 0x282a36),
];

pub const LIGHT_SURFACE_THEMES: &[(&str, &str, u32)] = &[
    ("light", "Light", 0xffffff),
    ("catppuccin-latte", "Catppuccin Latte", 0xeff1f5),
    ("rose-pine-dawn", "Rosé Pine Dawn", 0xfaf4ed),
    ("nord-light", "Nord Light", 0xeceff4),
    ("solarized-light", "Solarized Light", 0xfdf6e3),
];

// ---------------------------------------------------------------------------
// Pure Stepper & Formatting Helpers
// ---------------------------------------------------------------------------

fn step_scale_pct(current: f32, delta_steps: i32, step_pct: i32, min_pct: i32, max_pct: i32) -> f32 {
    let safe = if current.is_finite() { current } else { 1.0 };
    let cur_pct = (safe * 100.0).round() as i32;
    let next_pct = (cur_pct + delta_steps.saturating_mul(step_pct)).clamp(min_pct, max_pct);
    (next_pct as f32) / 100.0
}

pub fn step_prose_scale(current: f32, delta_steps: i32) -> f32 {
    step_scale_pct(
        current,
        delta_steps,
        FONT_SCALE_STEP_PCT,
        PROSE_SCALE_MIN_PCT,
        PROSE_SCALE_MAX_PCT,
    )
}

pub fn step_code_scale(current: f32, delta_steps: i32) -> f32 {
    step_scale_pct(
        current,
        delta_steps,
        FONT_SCALE_STEP_PCT,
        CODE_SCALE_MIN_PCT,
        CODE_SCALE_MAX_PCT,
    )
}

pub fn step_thinking_max_height(current: u16, delta_steps: i32) -> u16 {
    let next = (current as i32)
        .saturating_add(delta_steps.saturating_mul(THINKING_HEIGHT_STEP_PX as i32))
        .clamp(THINKING_HEIGHT_MIN_PX as i32, THINKING_HEIGHT_MAX_PX as i32);
    next as u16
}

pub fn step_shell_cmd_lines(current: u16, delta_steps: i32) -> u16 {
    let next = (current as i32)
        .saturating_add(delta_steps)
        .clamp(SHELL_CMD_LINES_MIN as i32, SHELL_CMD_LINES_MAX as i32);
    next as u16
}

pub fn step_shell_output_lines(current: u16, delta_steps: i32) -> u16 {
    let next = (current as i32)
        .saturating_add(delta_steps)
        .clamp(SHELL_OUTPUT_LINES_MIN as i32, SHELL_OUTPUT_LINES_MAX as i32);
    next as u16
}

pub fn format_scale_pct(scale: f32) -> String {
    let safe = if scale.is_finite() { scale } else { 1.0 };
    format!("{}%", (safe * 100.0).round() as i32)
}

fn preset_short_tagline(preset: AgentSurfacePreset) -> &'static str {
    match preset {
        AgentSurfacePreset::TernMinimal => "Minimal header · 780px · Pill",
        AgentSurfacePreset::CompactDense => "Dense · 940px · Pill",
        AgentSurfacePreset::StudioRich => "Standard · Split diffs · Live",
        AgentSurfacePreset::ZenCanvas => "Hidden chrome · 660px · Calm",
        AgentSurfacePreset::CodeReview => "Full width · Split diffs",
        AgentSurfacePreset::ShellConsole => "Dense · 32 output lines",
        AgentSurfacePreset::DeepDive => "Roomy · Expanded thinking",
        AgentSurfacePreset::QuickChat => "Suggestions · Chat only",
        AgentSurfacePreset::SidePanel => "Narrow · Compact cards",
        AgentSurfacePreset::ReadingRoom => "Large prose · Quiet",
        AgentSurfacePreset::Presentation => "Wide · Largest text",
        AgentSurfacePreset::AgentMonitor => "Live agents · Token usage",
    }
}

fn drawer_shadows() -> Vec<BoxShadow> {
    let mut shadows = frame_shadows();
    shadows.extend(surface_shadows());
    shadows
}

fn apply_field_mutation(
    mutate: &SurfaceMutateFn,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut AgentSurfaceConfig) + 'static,
) {
    mutate(
        Box::new(move |cfg| {
            f(cfg);
            cfg.sanitize();
            cfg.preset = cfg.matching_preset();
        }),
        window,
        cx,
    );
}

// ---------------------------------------------------------------------------
// Public Entry Point
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_agent_customize_drawer(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    on_mutate: impl Fn(Box<dyn FnOnce(&mut AgentSurfaceConfig)>, &mut Window, &mut App) + Clone + 'static,
    on_open_full_settings: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mutate: SurfaceMutateFn = Rc::new(on_mutate);
    let close_cb: DrawerCloseFn = Rc::new(on_close);
    let close_btn = Rc::clone(&close_cb);
    let close_scrim = Rc::clone(&close_cb);
    let hover_bg = bt.element_hover;
    let active_preset = surface.matching_preset().or(surface.preset);
    let preset_pill_label = active_preset.map(|p| p.label()).unwrap_or("Custom");

    let mutate_reset = Rc::clone(&mutate);
    let header = div()
        .w_full()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .border_b_1()
        .border_color(bt.border_faint)
        .bg(bt.band)
        .flex_shrink_0()
        .flex()
        .flex_col()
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
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .size(px(24.0))
                                .rounded(px(6.5))
                                .bg(bt.accent.opacity(0.16))
                                .border_1()
                                .border_color(bt.accent.opacity(0.35))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    bicons::icon(glyph::SlidersHorizontal)
                                        .size(px(13.0))
                                        .text_color(bt.accent),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .truncate()
                                .child("Customize Emu Surface"),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id(("acd-reset-btn", pane_key))
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .on_click(move |_, window, cx| {
                                    mutate_reset(
                                        Box::new(|cfg| {
                                            cfg.apply_preset(AgentSurfacePreset::TernMinimal);
                                        }),
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::RotateCcw)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text_muted)
                                        .child("Reset"),
                                ),
                        )
                        .child(
                            div()
                                .id(("acd-close-btn", pane_key))
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(move |ev, window, cx| {
                                    close_btn(ev, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(13.5))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(6.5))
                        .py(px(2.0))
                        .rounded(px(4.5))
                        .bg(bt.accent.opacity(0.12))
                        .border_1()
                        .border_color(bt.accent.opacity(0.28))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.0))
                        .text_color(bt.accent)
                        .child(preset_pill_label),
                )
                .child(
                    div()
                        .id(("acd-open-full-settings", pane_key))
                        .px(px(7.0))
                        .py(px(2.5))
                        .rounded(px(5.5))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .on_click(move |ev, window, cx| {
                            on_open_full_settings(ev, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .child("Full Runtime Settings…"),
                        )
                        .child(
                            bicons::icon(glyph::ExternalLink)
                                .size(px(10.5))
                                .text_color(bt.text_faint),
                        ),
                ),
        );

    let sections: Vec<AnyElement> = vec![
        render_presets_section(pane_key, active_preset, bt, &mutate),
        render_chrome_layout_section(pane_key, surface, bt, &mutate),
        render_typography_markdown_section(pane_key, surface, bt, &mutate),
        render_messages_thinking_section(pane_key, surface, bt, &mutate),
        render_tools_shell_diffs_section(pane_key, surface, bt, &mutate),
        render_composer_status_section(pane_key, surface, bt, &mutate),
        render_palette_motion_section(pane_key, surface, bt, &mutate),
    ];

    let drawer_panel = div()
        .id(("agent-customize-drawer", pane_key))
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .w(px(348.0))
        .max_w_full()
        .h_full()
        .occlude()
        .bg(bt.surface_overlay)
        .border_l_1()
        .border_color(bt.border_strong)
        .shadow(drawer_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("agent-customize-vp-{pane_key}")),
                        div()
                            .id(("agent-customize-list", pane_key))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .px(px(12.0))
                            .py(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .children(sections),
                        Axis::Vertical,
                    )
                    .fill(),
                ),
        );

    div()
        .id(("agent-customize-overlay", pane_key))
        .absolute()
        .inset_0()
        .occlude()
        .child(
            div()
                .id(("agent-customize-scrim", pane_key))
                .absolute()
                .inset_0()
                .bg(bt.scrim().opacity(0.32))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(move |ev, window, cx| {
                    close_scrim(ev, window, cx);
                    cx.stop_propagation();
                }),
        )
        .child(drawer_panel)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 1. Presets (two columns)
// ---------------------------------------------------------------------------

fn render_presets_section(
    pane_key: u64,
    active_preset: Option<AgentSurfacePreset>,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let mut cards = AgentSurfacePreset::ALL
        .iter()
        .enumerate()
        .map(|(idx, &preset)| {
            let is_active = active_preset == Some(preset);
            let hover_bg = bt.element_hover;
            let m = Rc::clone(mutate);
            div()
                .id((
                    "acd-preset-card",
                    pane_key.wrapping_mul(17).wrapping_add(idx as u64),
                ))
                .flex_1()
                .min_w_0()
                .p(px(9.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .border_1()
                .when(is_active, |el| {
                    el.bg(bt.accent.opacity(0.15))
                        .border_color(bt.accent.opacity(0.68))
                })
                .when(!is_active, |el| {
                    el.bg(bt.surface_raised)
                        .border_color(bt.border_faint)
                        .hover(move |s| s.bg(hover_bg))
                })
                .flex()
                .flex_col()
                .gap(px(3.5))
                .on_click(move |_, window, cx| {
                    m(Box::new(move |cfg| cfg.apply_preset(preset)), window, cx);
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(12.0))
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
                        .text_size(px(10.0))
                        .text_color(bt.text_faint)
                        .child(preset_short_tagline(preset)),
                )
                .into_any_element()
        });

    let mut rows = Vec::new();
    while let Some(first) = cards.next() {
        rows.push(
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap(px(7.0))
                .child(first)
                .children(cards.next())
                .into_any_element(),
        );
    }
    section_card("Presets", glyph::Sparkles, bt, rows)
}

// ---------------------------------------------------------------------------
// 2. Chrome & Layout
// ---------------------------------------------------------------------------

fn render_chrome_layout_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let header_items = [
        ("Minimal", AgentHeaderStyle::Minimal),
        ("Standard", AgentHeaderStyle::Standard),
        ("Hidden", AgentHeaderStyle::Hidden),
    ];
    let width_items = [
        ("Narrow", AgentTranscriptWidth::Narrow),
        ("Balanced", AgentTranscriptWidth::Balanced),
        ("Wide", AgentTranscriptWidth::Wide),
        ("Full", AgentTranscriptWidth::Full),
    ];
    let density_items = [
        ("Compact", AgentLayoutDensity::Compact),
        ("Balanced", AgentLayoutDensity::Balanced),
        ("Comfortable", AgentLayoutDensity::Comfortable),
    ];
    let hero_items = [
        ("Emu Brand", AgentEmptyHeroStyle::TernBrand),
        ("Minimal", AgentEmptyHeroStyle::Minimal),
        ("Suggestions", AgentEmptyHeroStyle::Suggestions),
        ("Blank", AgentEmptyHeroStyle::Blank),
    ];

    section_card(
        "Chrome & Layout",
        glyph::LayoutTemplate,
        bt,
        vec![
            render_segmented_field(
                pane_key,
                "header-style",
                "Header Style",
                &header_items,
                surface.header_style,
                bt,
                mutate,
                |cfg, v| cfg.header_style = v,
            ),
            render_segmented_field(
                pane_key,
                "transcript-width",
                "Transcript Width",
                &width_items,
                surface.transcript_width,
                bt,
                mutate,
                |cfg, v| cfg.transcript_width = v,
            ),
            render_segmented_field(
                pane_key,
                "layout-density",
                "Density",
                &density_items,
                surface.density,
                bt,
                mutate,
                |cfg, v| cfg.density = v,
            ),
            render_wrap_pill_field(
                pane_key,
                "empty-hero",
                "Empty Hero",
                &hero_items,
                surface.empty_hero_style,
                bt,
                mutate,
                |cfg, v| cfg.empty_hero_style = v,
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
// 3. Typography & Markdown
// ---------------------------------------------------------------------------

fn render_typography_markdown_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let prose_val = surface.prose_font_scale;
    let code_val = surface.code_font_scale;
    let prose_min = (prose_val * 100.0).round() as i32 <= PROSE_SCALE_MIN_PCT;
    let prose_max = (prose_val * 100.0).round() as i32 >= PROSE_SCALE_MAX_PCT;
    let code_min = (code_val * 100.0).round() as i32 <= CODE_SCALE_MIN_PCT;
    let code_max = (code_val * 100.0).round() as i32 >= CODE_SCALE_MAX_PCT;

    let m_prose_dec = Rc::clone(mutate);
    let m_prose_inc = Rc::clone(mutate);
    let m_code_dec = Rc::clone(mutate);
    let m_code_inc = Rc::clone(mutate);

    section_card(
        "Typography & Markdown",
        glyph::Type,
        bt,
        vec![
            render_stepper_row(
                pane_key,
                "prose-scale",
                "Prose Scale",
                format_scale_pct(prose_val),
                prose_min,
                prose_max,
                bt,
                move |window, cx| {
                    apply_field_mutation(&m_prose_dec, window, cx, |cfg| {
                        cfg.prose_font_scale = step_prose_scale(cfg.prose_font_scale, -1);
                    });
                },
                move |window, cx| {
                    apply_field_mutation(&m_prose_inc, window, cx, |cfg| {
                        cfg.prose_font_scale = step_prose_scale(cfg.prose_font_scale, 1);
                    });
                },
            ),
            render_stepper_row(
                pane_key,
                "code-scale",
                "Code Scale",
                format_scale_pct(code_val),
                code_min,
                code_max,
                bt,
                move |window, cx| {
                    apply_field_mutation(&m_code_dec, window, cx, |cfg| {
                        cfg.code_font_scale = step_code_scale(cfg.code_font_scale, -1);
                    });
                },
                move |window, cx| {
                    apply_field_mutation(&m_code_inc, window, cx, |cfg| {
                        cfg.code_font_scale = step_code_scale(cfg.code_font_scale, 1);
                    });
                },
            ),
            card_hairline(bt),
            render_toggle_row(
                pane_key,
                "large-headings",
                "Large Headings",
                surface.large_headings,
                bt,
                mutate,
                |cfg| cfg.large_headings = !cfg.large_headings,
            ),
            render_toggle_row(
                pane_key,
                "colorful-markdown",
                "Colorful Markdown",
                surface.colorful_markdown,
                bt,
                mutate,
                |cfg| cfg.colorful_markdown = !cfg.colorful_markdown,
            ),
            render_toggle_row(
                pane_key,
                "render-mermaid",
                "Render Mermaid",
                surface.render_mermaid,
                bt,
                mutate,
                |cfg| cfg.render_mermaid = !cfg.render_mermaid,
            ),
            render_toggle_row(
                pane_key,
                "render-svg-figures",
                "Render SVG Figures",
                surface.render_svg_figures,
                bt,
                mutate,
                |cfg| cfg.render_svg_figures = !cfg.render_svg_figures,
            ),
            render_toggle_row(
                pane_key,
                "render-embedded-images",
                "Embedded Images",
                surface.render_embedded_images,
                bt,
                mutate,
                |cfg| cfg.render_embedded_images = !cfg.render_embedded_images,
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
// 4. Messages & Thinking
// ---------------------------------------------------------------------------

fn render_messages_thinking_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let align_items = [
        ("Right Pill", UserBubbleAlignment::RightPill),
        ("Left Card", UserBubbleAlignment::LeftCard),
        ("Full Band", UserBubbleAlignment::FullBand),
    ];
    let bubble_items = [
        ("Soft Fill", UserBubbleStyle::SoftFill),
        ("Bordered", UserBubbleStyle::Bordered),
        ("Accent Tint", UserBubbleStyle::AccentTint),
        ("Minimal", UserBubbleStyle::Minimal),
    ];
    let thinking_items = [
        ("Tern Narrative", AgentThinkingStyle::TernNarrative),
        ("Pill", AgentThinkingStyle::CollapsiblePill),
        ("Hairline", AgentThinkingStyle::Hairline),
        ("Expanded", AgentThinkingStyle::Expanded),
        ("Hidden", AgentThinkingStyle::Hidden),
    ];

    let max_h = surface.thinking_max_height_px;
    let m_h_dec = Rc::clone(mutate);
    let m_h_inc = Rc::clone(mutate);

    section_card(
        "Messages & Thinking",
        glyph::Brain,
        bt,
        vec![
            render_segmented_field(
                pane_key,
                "user-align",
                "User Alignment",
                &align_items,
                surface.user_bubble_alignment,
                bt,
                mutate,
                |cfg, v| cfg.user_bubble_alignment = v,
            ),
            render_wrap_pill_field(
                pane_key,
                "user-style",
                "User Style",
                &bubble_items,
                surface.user_bubble_style,
                bt,
                mutate,
                |cfg, v| cfg.user_bubble_style = v,
            ),
            render_wrap_pill_field(
                pane_key,
                "thinking-style",
                "Thinking Style",
                &thinking_items,
                surface.thinking_style,
                bt,
                mutate,
                |cfg, v| cfg.thinking_style = v,
            ),
            render_stepper_row(
                pane_key,
                "thinking-max-h",
                "Expanded Max Height",
                format!("{max_h}px"),
                max_h <= THINKING_HEIGHT_MIN_PX,
                max_h >= THINKING_HEIGHT_MAX_PX,
                bt,
                move |window, cx| {
                    apply_field_mutation(&m_h_dec, window, cx, |cfg| {
                        cfg.thinking_max_height_px =
                            step_thinking_max_height(cfg.thinking_max_height_px, -1);
                    });
                },
                move |window, cx| {
                    apply_field_mutation(&m_h_inc, window, cx, |cfg| {
                        cfg.thinking_max_height_px =
                            step_thinking_max_height(cfg.thinking_max_height_px, 1);
                    });
                },
            ),
            card_hairline(bt),
            render_toggle_row(
                pane_key,
                "omit-thinking-summaries",
                "Omit Thinking Summaries",
                surface.omit_thinking_summaries,
                bt,
                mutate,
                |cfg| cfg.omit_thinking_summaries = !cfg.omit_thinking_summaries,
            ),
            render_toggle_row(
                pane_key,
                "show-turn-time",
                "Show Turn Time",
                surface.show_turn_time,
                bt,
                mutate,
                |cfg| cfg.show_turn_time = !cfg.show_turn_time,
            ),
            render_toggle_row(
                pane_key,
                "show-token-usage",
                "Show Token Usage",
                surface.show_token_usage,
                bt,
                mutate,
                |cfg| cfg.show_token_usage = !cfg.show_token_usage,
            ),
            render_toggle_row(
                pane_key,
                "show-token-cost",
                "Show Cost",
                surface.show_token_cost,
                bt,
                mutate,
                |cfg| cfg.show_token_cost = !cfg.show_token_cost,
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
// 5. Tools, Shell & Diffs
// ---------------------------------------------------------------------------

fn render_tools_shell_diffs_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let tool_items = [
        ("Tern Inline", AgentToolDisplayMode::TernInline),
        ("Compact", AgentToolDisplayMode::Compact),
        ("Verbose", AgentToolDisplayMode::Verbose),
        ("Hidden", AgentToolDisplayMode::Hidden),
    ];
    let diff_items = [
        ("Unified", AgentDiffStyle::InlineUnified),
        ("Split", AgentDiffStyle::Split),
        ("Compact", AgentDiffStyle::Compact),
    ];

    let cmd_lines = surface.shell_cmd_preview_lines;
    let out_lines = surface.shell_output_preview_lines;
    let m_cmd_dec = Rc::clone(mutate);
    let m_cmd_inc = Rc::clone(mutate);
    let m_out_dec = Rc::clone(mutate);
    let m_out_inc = Rc::clone(mutate);

    section_card(
        "Tools, Shell & Diffs",
        glyph::Wrench,
        bt,
        vec![
            render_wrap_pill_field(
                pane_key,
                "tool-display",
                "Tool Display",
                &tool_items,
                surface.tool_display_mode,
                bt,
                mutate,
                |cfg, v| cfg.tool_display_mode = v,
            ),
            render_segmented_field(
                pane_key,
                "diff-style",
                "Diff Style",
                &diff_items,
                surface.diff_style,
                bt,
                mutate,
                |cfg, v| cfg.diff_style = v,
            ),
            render_stepper_row(
                pane_key,
                "shell-cmd-lines",
                "Shell Cmd Lines",
                cmd_lines.to_string(),
                cmd_lines <= SHELL_CMD_LINES_MIN,
                cmd_lines >= SHELL_CMD_LINES_MAX,
                bt,
                move |window, cx| {
                    apply_field_mutation(&m_cmd_dec, window, cx, |cfg| {
                        cfg.shell_cmd_preview_lines =
                            step_shell_cmd_lines(cfg.shell_cmd_preview_lines, -1);
                    });
                },
                move |window, cx| {
                    apply_field_mutation(&m_cmd_inc, window, cx, |cfg| {
                        cfg.shell_cmd_preview_lines =
                            step_shell_cmd_lines(cfg.shell_cmd_preview_lines, 1);
                    });
                },
            ),
            render_stepper_row(
                pane_key,
                "shell-out-lines",
                "Shell Output Lines",
                out_lines.to_string(),
                out_lines <= SHELL_OUTPUT_LINES_MIN,
                out_lines >= SHELL_OUTPUT_LINES_MAX,
                bt,
                move |window, cx| {
                    apply_field_mutation(&m_out_dec, window, cx, |cfg| {
                        cfg.shell_output_preview_lines =
                            step_shell_output_lines(cfg.shell_output_preview_lines, -1);
                    });
                },
                move |window, cx| {
                    apply_field_mutation(&m_out_inc, window, cx, |cfg| {
                        cfg.shell_output_preview_lines =
                            step_shell_output_lines(cfg.shell_output_preview_lines, 1);
                    });
                },
            ),
            card_hairline(bt),
            render_toggle_row(
                pane_key,
                "group-file-reads",
                "Group File Reads",
                surface.group_file_reads,
                bt,
                mutate,
                |cfg| cfg.group_file_reads = !cfg.group_file_reads,
            ),
            render_toggle_row(
                pane_key,
                "shell-syntax-highlight",
                "Shell Syntax Highlight",
                surface.shell_syntax_highlight,
                bt,
                mutate,
                |cfg| cfg.shell_syntax_highlight = !cfg.shell_syntax_highlight,
            ),
            render_toggle_row(
                pane_key,
                "diff-line-numbers",
                "Diff Line Numbers",
                surface.diff_line_numbers,
                bt,
                mutate,
                |cfg| cfg.diff_line_numbers = !cfg.diff_line_numbers,
            ),
            render_toggle_row(
                pane_key,
                "color-blind-diff",
                "Color-Blind Diff Blue",
                surface.color_blind_mode,
                bt,
                mutate,
                |cfg| cfg.color_blind_mode = !cfg.color_blind_mode,
            ),
            render_toggle_row(
                pane_key,
                "subagent-live-preview",
                "Subagent Live Preview",
                surface.subagent_live_preview,
                bt,
                mutate,
                |cfg| cfg.subagent_live_preview = !cfg.subagent_live_preview,
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
// 6. Composer & Status Line
// ---------------------------------------------------------------------------

fn render_composer_status_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let shape_items = [
        ("Floating Pill", AgentComposerShape::FloatingPill),
        ("Status Band", AgentComposerShape::StatusBand),
        ("Minimal Bar", AgentComposerShape::MinimalBar),
        ("Bordered Box", AgentComposerShape::BorderedBox),
    ];
    let preset_items = [
        ("Default", AgentStatusLinePreset::Default),
        ("Compact", AgentStatusLinePreset::Compact),
        ("Detailed", AgentStatusLinePreset::Detailed),
        ("Minimal", AgentStatusLinePreset::Minimal),
        ("Powerline", AgentStatusLinePreset::Powerline),
    ];
    let context_items = [
        ("Embedded", AgentContextLineMode::Embedded),
        ("Top Bar", AgentContextLineMode::TopBar),
        ("Meter Only", AgentContextLineMode::MeterOnly),
        ("Off", AgentContextLineMode::Off),
    ];
    let picker_items = [
        ("Anchored Popover", AgentModelPickerStyle::AnchoredPopover),
        ("Centered Modal", AgentModelPickerStyle::CenteredModal),
    ];

    let seg = &surface.segments;
    let segment_chips: Vec<AnyElement> = vec![
        render_segment_chip(
            pane_key,
            "seg-model",
            "Model Pill",
            seg.show_model_pill,
            bt,
            mutate,
            |cfg| cfg.segments.show_model_pill = !cfg.segments.show_model_pill,
        ),
        render_segment_chip(
            pane_key,
            "seg-provider",
            "Provider Icon",
            seg.show_provider_icon,
            bt,
            mutate,
            |cfg| cfg.segments.show_provider_icon = !cfg.segments.show_provider_icon,
        ),
        render_segment_chip(
            pane_key,
            "seg-thinking",
            "Thinking Badge",
            seg.show_thinking_badge,
            bt,
            mutate,
            |cfg| cfg.segments.show_thinking_badge = !cfg.segments.show_thinking_badge,
        ),
        render_segment_chip(
            pane_key,
            "seg-cwd",
            "Working Dir",
            seg.show_cwd,
            bt,
            mutate,
            |cfg| cfg.segments.show_cwd = !cfg.segments.show_cwd,
        ),
        render_segment_chip(
            pane_key,
            "seg-git",
            "Git Branch",
            seg.show_git_branch,
            bt,
            mutate,
            |cfg| cfg.segments.show_git_branch = !cfg.segments.show_git_branch,
        ),
        render_segment_chip(
            pane_key,
            "seg-context",
            "Context %",
            seg.show_context_meter,
            bt,
            mutate,
            |cfg| cfg.segments.show_context_meter = !cfg.segments.show_context_meter,
        ),
        render_segment_chip(
            pane_key,
            "seg-cost",
            "Cost",
            seg.show_cost_pill,
            bt,
            mutate,
            |cfg| cfg.segments.show_cost_pill = !cfg.segments.show_cost_pill,
        ),
        render_segment_chip(
            pane_key,
            "seg-gen-rate",
            "Gen Rate",
            seg.show_generation_rate,
            bt,
            mutate,
            |cfg| cfg.segments.show_generation_rate = !cfg.segments.show_generation_rate,
        ),
        render_segment_chip(
            pane_key,
            "seg-hooks",
            "Hook Status",
            seg.show_hook_status,
            bt,
            mutate,
            |cfg| cfg.segments.show_hook_status = !cfg.segments.show_hook_status,
        ),
        render_segment_chip(
            pane_key,
            "seg-perm",
            "Permission Mode",
            seg.show_permission_badge,
            bt,
            mutate,
            |cfg| cfg.segments.show_permission_badge = !cfg.segments.show_permission_badge,
        ),
    ];

    let mut chip_rows: Vec<AnyElement> = Vec::new();
    let mut iter = segment_chips.into_iter();
    while let Some(left) = iter.next() {
        let right = iter.next();
        chip_rows.push(
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(left)
                .when_some(right, |el, r| el.child(r))
                .into_any_element(),
        );
    }

    section_card(
        "Composer & Status Line",
        glyph::PanelBottom,
        bt,
        vec![
            render_wrap_pill_field(
                pane_key,
                "composer-shape",
                "Composer Shape",
                &shape_items,
                surface.composer_shape,
                bt,
                mutate,
                |cfg, v| cfg.composer_shape = v,
            ),
            render_wrap_pill_field(
                pane_key,
                "status-preset",
                "Status Line Preset",
                &preset_items,
                surface.status_line_preset,
                bt,
                mutate,
                |cfg, v| cfg.status_line_preset = v,
            ),
            render_wrap_pill_field(
                pane_key,
                "context-bar",
                "Context Bar",
                &context_items,
                surface.context_reactive_line,
                bt,
                mutate,
                |cfg, v| cfg.context_reactive_line = v,
            ),
            render_segmented_field(
                pane_key,
                "model-picker",
                "Model Picker",
                &picker_items,
                surface.model_picker_style,
                bt,
                mutate,
                |cfg, v| cfg.model_picker_style = v,
            ),
            render_toggle_row(
                pane_key,
                "transparent-status-line",
                "Transparent Status Line",
                surface.transparent_status_line,
                bt,
                mutate,
                |cfg| cfg.transparent_status_line = !cfg.transparent_status_line,
            ),
            card_hairline(bt),
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child("Status Segments"),
                )
                .children(chip_rows)
                .into_any_element(),
        ],
    )
}

// ---------------------------------------------------------------------------
// 7. Surface Palette & Motion
// ---------------------------------------------------------------------------

fn render_palette_motion_section(
    pane_key: u64,
    surface: &AgentSurfaceConfig,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let is_dark = bt.appearance.is_dark();
    let (surface_heading, theme_catalog, active_slug, id_prefix) = if is_dark {
        (
            "Dark Surface",
            DARK_SURFACE_THEMES,
            surface.dark_surface_theme.as_str(),
            "acd-dark-theme",
        )
    } else {
        (
            "Light Surface",
            LIGHT_SURFACE_THEMES,
            surface.light_surface_theme.as_str(),
            "acd-light-theme",
        )
    };
    let theme_pills: Vec<AnyElement> = theme_catalog
        .iter()
        .enumerate()
        .map(|(idx, &(slug, label, swatch_hex))| {
            let active = active_slug.eq_ignore_ascii_case(slug);
            let m = Rc::clone(mutate);
            div()
                .id((
                    id_prefix,
                    pane_key.wrapping_mul(41).wrapping_add(idx as u64),
                ))
                .px(px(8.0))
                .py(px(4.5))
                .rounded(px(6.5))
                .cursor_pointer()
                .border_1()
                .when(active, |el| {
                    el.bg(bt.accent.opacity(0.16))
                        .border_color(bt.accent.opacity(0.65))
                })
                .when(!active, |el| {
                    el.bg(bt.surface_raised)
                        .border_color(bt.border_faint)
                        .hover(move |s| s.bg(hover_bg))
                })
                .flex()
                .items_center()
                .gap(px(5.5))
                .on_click(move |_, window, cx| {
                    apply_field_mutation(&m, window, cx, move |cfg| {
                        if is_dark {
                            cfg.dark_surface_theme = slug.to_string();
                        } else {
                            cfg.light_surface_theme = slug.to_string();
                        }
                    });
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .flex_none()
                        .bg(rgb(swatch_hex))
                        .border_1()
                        .border_color(bt.border_strong),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .whitespace_nowrap()
                        .child(label),
                )
                .into_any_element()
        })
        .collect();

    let motion_items = [
        ("Full", AgentMotionMode::Full),
        ("Reduced", AgentMotionMode::Reduced),
        ("Off", AgentMotionMode::Off),
    ];

    section_card(
        "Surface Palette & Motion",
        glyph::Palette,
        bt,
        vec![
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(surface_heading),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(theme_pills),
                )
                .into_any_element(),
            render_segmented_field(
                pane_key,
                "backdrop-tint",
                "Backdrop",
                &[
                    ("Shell", 0),
                    ("Mist", 15),
                    ("Frost", 35),
                    ("Smoke", 60),
                    ("Solid", 100),
                ],
                surface.backdrop_tint,
                bt,
                mutate,
                |cfg, v| cfg.backdrop_tint = v,
            ),
            render_toggle_row(
                pane_key,
                "session-accent",
                "Session Accent",
                surface.session_accent,
                bt,
                mutate,
                |cfg| cfg.session_accent = !cfg.session_accent,
            ),
            render_segmented_field(
                pane_key,
                "motion-mode",
                "Motion",
                &motion_items,
                surface.motion,
                bt,
                mutate,
                |cfg, v| cfg.motion = v,
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
// Reusable Drawer Primitives (Single-Hover, Zoom-Safe)
// ---------------------------------------------------------------------------

fn section_card(
    title: &'static str,
    icon_bytes: &'static [u8],
    bt: &BezelTheme,
    children: Vec<AnyElement>,
) -> AnyElement {
    div()
        .w_full()
        .rounded(px(10.0))
        .bg(bt.bg)
        .border_1()
        .border_color(bt.border_faint)
        .p(px(11.0))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(bt.accent),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child(title),
                ),
        )
        .children(children)
        .into_any_element()
}

fn card_hairline(bt: &BezelTheme) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(bt.border_faint)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_segmented_field<T: Copy + PartialEq + 'static>(
    pane_key: u64,
    key: &'static str,
    label: &'static str,
    options: &[(&'static str, T)],
    current: T,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
    setter: impl Fn(&mut AgentSurfaceConfig, T) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let buttons: Vec<AnyElement> = options
        .iter()
        .enumerate()
        .map(|(idx, &(opt_label, val))| {
            let active = val == current;
            let m = Rc::clone(mutate);
            let set = setter.clone();
            div()
                .id(SharedString::from(format!("acd-seg-{key}-{pane_key}-{idx}")))
                .flex_1()
                .min_w_0()
                .h(px(24.0))
                .px(px(6.0))
                .rounded(px(5.5))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .when(active, |el| {
                    el.bg(bt.accent.opacity(0.20))
                        .border_1()
                        .border_color(bt.accent.opacity(0.55))
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| {
                    let set_inner = set.clone();
                    apply_field_mutation(&m, window, cx, move |cfg| set_inner(cfg, val));
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .truncate()
                        .child(opt_label),
                )
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child(label),
        )
        .child(
            div()
                .w_full()
                .p(px(2.0))
                .rounded(px(7.5))
                .bg(bt.surface_raised)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_row()
                .gap(px(2.0))
                .children(buttons),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_wrap_pill_field<T: Copy + PartialEq + 'static>(
    pane_key: u64,
    key: &'static str,
    label: &'static str,
    options: &[(&'static str, T)],
    current: T,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
    setter: impl Fn(&mut AgentSurfaceConfig, T) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let pills: Vec<AnyElement> = options
        .iter()
        .enumerate()
        .map(|(idx, &(opt_label, val))| {
            let active = val == current;
            let m = Rc::clone(mutate);
            let set = setter.clone();
            div()
                .id(SharedString::from(format!("acd-pill-{key}-{pane_key}-{idx}")))
                .h(px(24.0))
                .px(px(8.5))
                .rounded(px(6.0))
                .cursor_pointer()
                .border_1()
                .when(active, |el| {
                    el.bg(bt.accent.opacity(0.18))
                        .border_color(bt.accent.opacity(0.60))
                })
                .when(!active, |el| {
                    el.bg(bt.surface_raised)
                        .border_color(bt.border_faint)
                        .hover(move |s| s.bg(hover_bg))
                })
                .flex()
                .items_center()
                .justify_center()
                .on_click(move |_, window, cx| {
                    let set_inner = set.clone();
                    apply_field_mutation(&m, window, cx, move |cfg| set_inner(cfg, val));
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .whitespace_nowrap()
                        .child(opt_label),
                )
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child(label),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(4.5))
                .children(pills),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_stepper_row(
    pane_key: u64,
    key: &'static str,
    label: &'static str,
    value_text: String,
    at_min: bool,
    at_max: bool,
    bt: &BezelTheme,
    on_dec: impl Fn(&mut Window, &mut App) + 'static,
    on_inc: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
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
                .text_size(px(11.5))
                .text_color(bt.text_muted)
                .truncate()
                .child(label),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .id(SharedString::from(format!("acd-step-dec-{key}-{pane_key}")))
                        .size(px(22.0))
                        .rounded(px(5.5))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!at_min, |el| {
                            el.cursor_pointer().hover(move |s| s.bg(hover_bg))
                        })
                        .when(at_min, |el| el.opacity(0.42))
                        .on_click(move |_, window, cx| {
                            if !at_min {
                                on_dec(window, cx);
                            }
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::Minus)
                                .size(px(11.0))
                                .text_color(bt.text_muted),
                        ),
                )
                .child(
                    div()
                        .min_w(px(44.0))
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(5.5))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(SharedString::from(value_text)),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("acd-step-inc-{key}-{pane_key}")))
                        .size(px(22.0))
                        .rounded(px(5.5))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!at_max, |el| {
                            el.cursor_pointer().hover(move |s| s.bg(hover_bg))
                        })
                        .when(at_max, |el| el.opacity(0.42))
                        .on_click(move |_, window, cx| {
                            if !at_max {
                                on_inc(window, cx);
                            }
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::Plus)
                                .size(px(11.0))
                                .text_color(bt.text_muted),
                        ),
                ),
        )
        .into_any_element()
}

fn render_toggle_row(
    pane_key: u64,
    key: &'static str,
    label: &'static str,
    checked: bool,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
    toggle_fn: impl Fn(&mut AgentSurfaceConfig) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let m = Rc::clone(mutate);

    let track_bg = if checked {
        if bt.accent.s > 0.01 {
            bt.accent_strong
        } else {
            bt.text
        }
    } else {
        bt.ink(0.18)
    };
    let thumb_bg: Hsla = if checked {
        bezel::theme::legible_on(track_bg, bt.solid, bt.on_solid)
    } else if bt.appearance.is_dark() {
        gpui::white().opacity(0.88)
    } else {
        gpui::white()
    };
    let thumb_left = if checked { 16.0 } else { 2.0 };
    let thumb_shadow = BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.22),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(2.0),
        spread_radius: px(0.0),
        inset: false,
    };

    div()
        .id(SharedString::from(format!("acd-tog-{key}-{pane_key}")))
        .w_full()
        .px(px(4.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .on_click(move |_, window, cx| {
            let f = toggle_fn.clone();
            apply_field_mutation(&m, window, cx, move |cfg| f(cfg));
            cx.stop_propagation();
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.5))
                .text_color(if checked { bt.text } else { bt.text_muted })
                .truncate()
                .child(label),
        )
        .child(
            div()
                .flex_none()
                .w(px(32.0))
                .h(px(18.0))
                .rounded_full()
                .bg(track_bg)
                .relative()
                .child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(thumb_left))
                        .size(px(14.0))
                        .rounded_full()
                        .bg(thumb_bg)
                        .shadow(vec![thumb_shadow]),
                ),
        )
        .into_any_element()
}

fn render_segment_chip(
    pane_key: u64,
    key: &'static str,
    label: &'static str,
    enabled: bool,
    bt: &BezelTheme,
    mutate: &SurfaceMutateFn,
    toggle_fn: impl Fn(&mut AgentSurfaceConfig) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let m = Rc::clone(mutate);

    div()
        .id(SharedString::from(format!("acd-chip-{key}-{pane_key}")))
        .flex_1()
        .min_w_0()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(6.5))
        .cursor_pointer()
        .border_1()
        .when(enabled, |el| {
            el.bg(bt.accent.opacity(0.15))
                .border_color(bt.accent.opacity(0.50))
        })
        .when(!enabled, |el| {
            el.bg(bt.surface_raised)
                .border_color(bt.border_faint)
                .hover(move |s| s.bg(hover_bg))
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(5.0))
        .on_click(move |_, window, cx| {
            let f = toggle_fn.clone();
            apply_field_mutation(&m, window, cx, move |cfg| f(cfg));
            cx.stop_propagation();
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(10.5))
                .font_weight(if enabled {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if enabled { bt.text } else { bt.text_faint })
                .truncate()
                .child(label),
        )
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .flex_none()
                .bg(if enabled { bt.accent } else { bt.border_strong }),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_and_code_scale_steppers_step_by_5pct_and_clamp() {
        assert!((step_prose_scale(1.0, 1) - 1.05).abs() < 1e-6);
        assert!((step_prose_scale(1.0, -1) - 0.95).abs() < 1e-6);
        assert!((step_prose_scale(0.85, -1) - 0.85).abs() < 1e-6);
        assert!((step_prose_scale(1.30, 1) - 1.30).abs() < 1e-6);
        assert!((step_prose_scale(1.0, 20) - 1.30).abs() < 1e-6);
        assert!((step_prose_scale(1.0, -20) - 0.85).abs() < 1e-6);
        assert!((step_prose_scale(f32::NAN, 1) - 1.05).abs() < 1e-6);

        assert!((step_code_scale(1.0, 1) - 1.05).abs() < 1e-6);
        assert!((step_code_scale(1.25, 1) - 1.25).abs() < 1e-6);
        assert!((step_code_scale(0.85, -1) - 0.85).abs() < 1e-6);
        assert_eq!(format_scale_pct(1.0), "100%");
        assert_eq!(format_scale_pct(0.85), "85%");
        assert_eq!(format_scale_pct(1.30), "130%");
        assert_eq!(format_scale_pct(f32::INFINITY), "100%");
    }

    #[test]
    fn thinking_height_and_shell_line_steppers_clamp_to_drawer_bounds() {
        assert_eq!(THINKING_HEIGHT_MIN_PX, MIN_THINKING_MAX_HEIGHT_PX);
        assert_eq!(THINKING_HEIGHT_MAX_PX, MAX_THINKING_MAX_HEIGHT_PX);
        assert_eq!(SHELL_CMD_LINES_MIN, MIN_SHELL_CMD_PREVIEW_LINES);
        assert_eq!(SHELL_CMD_LINES_MAX, MAX_SHELL_CMD_PREVIEW_LINES);
        assert_eq!(SHELL_OUTPUT_LINES_MIN, MIN_SHELL_OUTPUT_PREVIEW_LINES);
        assert_eq!(SHELL_OUTPUT_LINES_MAX, MAX_SHELL_OUTPUT_PREVIEW_LINES);

        assert_eq!(step_thinking_max_height(260, 1), 300);
        assert_eq!(step_thinking_max_height(260, -1), 220);
        assert_eq!(
            step_thinking_max_height(MIN_THINKING_MAX_HEIGHT_PX, -1),
            MIN_THINKING_MAX_HEIGHT_PX
        );
        assert_eq!(
            step_thinking_max_height(MAX_THINKING_MAX_HEIGHT_PX, 1),
            MAX_THINKING_MAX_HEIGHT_PX
        );

        assert_eq!(step_shell_cmd_lines(4, 1), 5);
        assert_eq!(
            step_shell_cmd_lines(MIN_SHELL_CMD_PREVIEW_LINES, -1),
            MIN_SHELL_CMD_PREVIEW_LINES
        );
        assert_eq!(
            step_shell_cmd_lines(MAX_SHELL_CMD_PREVIEW_LINES, 1),
            MAX_SHELL_CMD_PREVIEW_LINES
        );

        assert_eq!(step_shell_output_lines(8, 1), 9);
        assert_eq!(
            step_shell_output_lines(MIN_SHELL_OUTPUT_PREVIEW_LINES, -1),
            MIN_SHELL_OUTPUT_PREVIEW_LINES
        );
        assert_eq!(
            step_shell_output_lines(MAX_SHELL_OUTPUT_PREVIEW_LINES, 1),
            MAX_SHELL_OUTPUT_PREVIEW_LINES
        );
    }

    #[test]
    fn every_layout_has_a_drawer_tagline() {
        for &preset in AgentSurfacePreset::ALL {
            assert!(!preset_short_tagline(preset).is_empty());
        }
    }

    #[test]
    fn dark_and_light_surface_theme_catalogs_contain_all_expected_slugs() {
        let dark_slugs: Vec<&str> = DARK_SURFACE_THEMES.iter().map(|(s, _, _)| *s).collect();
        for expected in [
            "titanium",
            "charcoal",
            "tokyo-night",
            "catppuccin-mocha",
            "rose-pine",
            "nord",
            "gruvbox-dark",
            "dracula",
        ] {
            assert!(
                dark_slugs.contains(&expected),
                "missing dark surface theme {expected}"
            );
        }

        let light_slugs: Vec<&str> = LIGHT_SURFACE_THEMES.iter().map(|(s, _, _)| *s).collect();
        for expected in [
            "light",
            "catppuccin-latte",
            "rose-pine-dawn",
            "nord-light",
            "solarized-light",
        ] {
            assert!(
                light_slugs.contains(&expected),
                "missing light surface theme {expected}"
            );
        }
    }
}
