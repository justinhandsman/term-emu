use crate::components::text_input::TextInput;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{Theme as BezelTheme, frame_shadows, surface_shadows};
use bezel::ui::tooltip::Tooltip;
use bezel::ui::{popover, scroll};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, BoxShadow, ClickEvent, CursorStyle, DragMoveEvent, Empty,
    Entity, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    relative, rgb, rgba, svg,
};
use crate::assets::provider_icon_path;
use crate::theme::px;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};
use term_core::{
    ContextBreakdown, ContextSlice, PI_MODEL_CATALOG, PiAvailableModel, PiModelCatalogEntry,
    PiProviderSummary, PiThinkingLevel, UsageAnalyticsReport, UsageProviderQuota,
    pi_provider_display_name,
};

#[derive(Clone, Copy)]
struct ThinkingSliderDrag {
    pane_key: u64,
}

const HEATMAP_WEEKS: usize = 52;
const MONTH_ABBREVS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Computes the 0-based UTC calendar month (`0 = Jan ..= 11 = Dec`) from Unix seconds
/// using Howard Hinnant's civil-from-days integer algorithm (no external dependencies).
pub fn civil_month_from_unix_secs(unix_secs: u64) -> usize {
    let z = (unix_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (month as usize).saturating_sub(1).min(11)
}

/// Returns the current calendar month index (`0 = Jan ..= 11 = Dec`).
pub fn current_calendar_month_index() -> usize {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_month_from_unix_secs(secs)
}

/// Returns rolling 12-month abbreviations ending on `current_month_idx` (`0 = Jan ..= 11 = Dec`).
pub fn rolling_heatmap_month_labels(current_month_idx: usize) -> [&'static str; 12] {
    let start = (current_month_idx % 12 + 1) % 12;
    std::array::from_fn(|i| MONTH_ABBREVS[(start + i) % 12])
}

// ---------------------------------------------------------------------------
// Pure Formatting, Filtering & Palette Helpers
// ---------------------------------------------------------------------------

/// Formats a token count into a crisp compact readout (`420`, `8.6K`, `53K`, `200K`, `1.2M`).
pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    if tokens < 10_000 {
        let k = tokens as f64 / 1_000.0;
        let formatted = format!("{k:.1}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        return format!("{trimmed}K");
    }
    if tokens < 1_000_000 {
        let k = (tokens as f64 / 1_000.0).round() as u64;
        if k >= 1_000 {
            return "1M".to_string();
        }
        return format!("{k}K");
    }
    let m = tokens as f64 / 1_000_000.0;
    let formatted = format!("{m:.1}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}M")
}

fn format_compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        let m = count as f64 / 1_000_000.0;
        let s = format!("{m:.1}");
        format!("{}M", s.trim_end_matches('0').trim_end_matches('.'))
    } else if count >= 10_000 {
        format!("{}K", (count as f64 / 1_000.0).round() as u64)
    } else if count >= 1_000 {
        let k = count as f64 / 1_000.0;
        let s = format!("{k:.1}");
        format!("{}K", s.trim_end_matches('0').trim_end_matches('.'))
    } else {
        count.to_string()
    }
}

fn format_usd_whole(cost_usd: f64) -> String {
    let safe = if cost_usd.is_finite() && cost_usd > 0.0 {
        cost_usd
    } else {
        0.0
    };
    if safe > 0.0 && safe < 1.0 {
        format!("${safe:.2}")
    } else {
        format!("${safe:.0}")
    }
}

fn format_slice_percent(percent: f32) -> String {
    let safe = if percent.is_finite() && percent > 0.0 {
        percent
    } else {
        0.0
    };
    if safe == 0.0 {
        "0%".to_string()
    } else if safe < 10.0 {
        format!("{safe:.1}%")
    } else {
        format!("{safe:.0}%")
    }
}

/// Filters `PI_MODEL_CATALOG` by optional provider and search query, supporting `@role` tokens
/// (e.g. `@smol`, `@plan`, `@task`, `@vision`, `@default`) as well as substring matching on
/// `id`, `display_name`, `provider`, and role names.
pub fn filter_catalog_models(
    query: &str,
    provider_filter: Option<&'static str>,
) -> Vec<&'static PiModelCatalogEntry> {
    let provider_needle = provider_filter
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("all"));
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();

    PI_MODEL_CATALOG
        .iter()
        .filter(|entry| {
            if let Some(prov) = provider_needle
                && !entry.provider.eq_ignore_ascii_case(prov)
            {
                return false;
            }
            for token in &tokens {
                if let Some(role_raw) = token.strip_prefix('@') {
                    if role_raw.is_empty() {
                        if entry.roles.is_empty() {
                            return false;
                        }
                    } else if !entry
                        .roles
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(role_raw))
                    {
                        return false;
                    }
                } else {
                    let id_hit = entry.id.to_ascii_lowercase().contains(token.as_str());
                    let name_hit = entry
                        .display_name
                        .to_ascii_lowercase()
                        .contains(token.as_str());
                    let prov_hit = entry.provider.to_ascii_lowercase().contains(token.as_str());
                    let role_hit = entry
                        .roles
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(token.as_str()));
                    if !(id_hit || name_hit || prov_hit || role_hit) {
                        return false;
                    }
                }
            }
            true
        })
        .collect()
}

/// Filters live or fallback [`PiAvailableModel`] entries by search query (including `@role`
/// prefix filtering) and optional provider filter.
pub fn filter_available_models<'a>(
    models: &'a [PiAvailableModel],
    query: &str,
    provider_filter: Option<&str>,
) -> Vec<&'a PiAvailableModel> {
    let provider_needle = provider_filter
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();

    models
        .iter()
        .filter(|entry| {
            if let Some(prov) = provider_needle
                && !entry.provider.eq_ignore_ascii_case(prov)
            {
                return false;
            }
            for token in &tokens {
                if let Some(role_raw) = token.strip_prefix('@') {
                    if role_raw.is_empty() {
                        if entry.roles.is_empty() {
                            return false;
                        }
                    } else if !entry
                        .roles
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(role_raw))
                    {
                        return false;
                    }
                } else {
                    let id_hit = entry.id.to_ascii_lowercase().contains(token.as_str());
                    let name_hit = entry
                        .display_name
                        .to_ascii_lowercase()
                        .contains(token.as_str());
                    let prov_hit = entry.provider.to_ascii_lowercase().contains(token.as_str());
                    let role_hit = entry
                        .roles
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(token.as_str()));
                    if !(id_hit || name_hit || prov_hit || role_hit) {
                        return false;
                    }
                }
            }
            true
        })
        .collect()
}

/// Filters [`PiProviderSummary`] entries by a case-insensitive substring query across
/// provider `id`, `display_name`, and `auth_source`.
pub fn filter_providers<'a>(
    providers: &'a [PiProviderSummary],
    query: &str,
) -> Vec<&'a PiProviderSummary> {
    let needle = query.trim().to_ascii_lowercase();
    providers
        .iter()
        .filter(|p| {
            if needle.is_empty() {
                return true;
            }
            p.id.to_ascii_lowercase().contains(&needle)
                || p.display_name.to_ascii_lowercase().contains(&needle)
                || p.auth_source.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}

/// Maps a normalized horizontal slider position (`0.0..=1.0`) to a discrete [`PiThinkingLevel`]
/// from `levels` (falling back to `PiThinkingLevel::ALL` if `levels` is empty).
pub fn thinking_level_for_slider_ratio(
    levels: &[PiThinkingLevel],
    ratio: f32,
) -> PiThinkingLevel {
    let effective = if levels.is_empty() {
        PiThinkingLevel::ALL
    } else {
        levels
    };
    if effective.len() == 1 {
        return effective[0];
    }
    let clamped = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let max_idx = effective.len() - 1;
    let idx = (clamped * max_idx as f32).round() as usize;
    effective[idx.min(max_idx)]
}

/// Returns the normalized `[0.0, 1.0]` position of notch index `idx` within `len` discrete steps,
/// matching the exact snap center of the Thinking Slider thumb.
pub fn thinking_slider_notch_ratio(idx: usize, len: usize) -> f32 {
    if len <= 1 {
        0.0
    } else {
        (idx.min(len - 1) as f32) / ((len - 1) as f32)
    }
}

/// Maps a 5-step heatmap activity level (`0..=4`) to a surface or escalating vibrant purple tone.
pub fn heatmap_cell_color(level: u8, bt: &BezelTheme) -> Hsla {
    let base = if bt.accent.s > 0.08 {
        bt.accent
    } else {
        Hsla::from(rgb(0x8b5cf6))
    };
    match level {
        0 => bt.surface_raised.opacity(0.65),
        1 => base.opacity(0.28),
        2 => base.opacity(0.50),
        3 => base.opacity(0.74),
        _ => base.opacity(1.0),
    }
}

/// Maps a context breakdown slice `color_role` to crisp Tern editorial hues.
pub fn context_slice_color(role: &str, bt: &BezelTheme) -> Hsla {
    match role.trim().to_ascii_lowercase().as_str() {
        "purple" | "accent" => rgb(0xa855f7).into(),
        "indigo" => rgb(0x818cf8).into(),
        "pink" | "rose" => rgb(0xf472b6).into(),
        "emerald" => rgb(0x34d399).into(),
        "amber" => rgb(0xfbbf24).into(),
        "orange" => rgb(0xfb923c).into(),
        "violet" => rgb(0xc084fc).into(),
        "blue" => rgb(0x60a5fa).into(),
        "cyan" => rgb(0x22d3ee).into(),
        "teal" => rgb(0x2dd4bf).into(),
        "gray" | "slate" => rgb(0x94a3b8).into(),
        "buffer" | "warning" => rgba(0xd9a03bb8).into(),
        "free" | "muted" => bt.border_strong.opacity(0.45),
        _ => bt.accent,
    }
}

fn is_free_slice_role(role: &str) -> bool {
    matches!(role.trim().to_ascii_lowercase().as_str(), "free" | "muted")
}

pub fn provider_accent_color(provider: &str, bt: &BezelTheme) -> Hsla {
    let lower = provider.trim().to_ascii_lowercase();
    if lower.contains("anthropic") || lower.contains("claude") {
        rgb(0xd97757).into()
    } else if lower.contains("codex") {
        rgb(0x38bdf8).into()
    } else if lower.contains("openai") || lower.contains("gpt") {
        rgb(0x10a37f).into()
    } else if lower.contains("google") || lower.contains("vertex") || lower.contains("gemini") {
        rgb(0x60a5fa).into()
    } else if lower.contains("deepseek") {
        rgb(0x818cf8).into()
    } else if lower.contains("xai") || lower.contains("grok") {
        rgb(0xe2e8f0).into()
    } else if lower.contains("copilot") || lower.contains("github") {
        rgb(0xa78bfa).into()
    } else if lower.contains("bedrock") || lower.contains("amazon") || lower.contains("aws") {
        rgb(0xf59e0b).into()
    } else if lower.contains("openrouter") {
        rgb(0xc084fc).into()
    } else if lower.contains("mistral") {
        rgb(0xf97316).into()
    } else if lower.contains("kimi") || lower.contains("moonshot") {
        rgb(0x38bdf8).into()
    } else if lower.contains("ollama") || lower.contains("local") {
        rgb(0x94a3b8).into()
    } else {
        bt.text_muted
    }
}

/// Renders the authentic monochrome vector brand icon for an AI provider.
pub fn render_provider_brand_icon(provider: &str, size_px: f32, color: Hsla) -> AnyElement {
    svg()
        .path(provider_icon_path(provider))
        .size(px(size_px))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

fn thinking_slider_label(level: PiThinkingLevel) -> &'static str {
    match level {
        PiThinkingLevel::Off => "off",
        PiThinkingLevel::Minimal => "minimal",
        PiThinkingLevel::Low => "low",
        PiThinkingLevel::Medium => "medium",
        PiThinkingLevel::High => "high",
        PiThinkingLevel::XHigh => "xhigh",
        PiThinkingLevel::Max => "max",
    }
}

fn thinking_slider_tick_label(level: PiThinkingLevel) -> &'static str {
    match level {
        PiThinkingLevel::Off => "Off",
        PiThinkingLevel::Minimal => "Min",
        PiThinkingLevel::Low => "Low",
        PiThinkingLevel::Medium => "Med",
        PiThinkingLevel::High => "High",
        PiThinkingLevel::XHigh => "XH",
        PiThinkingLevel::Max => "Max",
    }
}

fn is_primary_role(role: &str) -> bool {
    matches!(role, "default" | "task" | "subagent")
}

fn quota_status_color(remaining_pct: u8, bt: &BezelTheme) -> Hsla {
    if remaining_pct >= 40 {
        bt.success
    } else if remaining_pct >= 15 {
        bt.warning
    } else {
        bt.danger
    }
}

fn modal_shadows() -> Vec<gpui::BoxShadow> {
    let mut shadows = frame_shadows();
    shadows.extend(surface_shadows());
    shadows
}

fn render_close_icon_button(
    id: impl Into<gpui::ElementId>,
    bt: &BezelTheme,
    on_close: Rc<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    div()
        .id(id)
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .text_color(bt.text_muted)
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |event, window, cx| {
            on_close(event, window, cx);
            cx.stop_propagation();
        })
        .child(bicons::icon(glyph::X).size(px(13.5)).text_color(bt.text_muted))
        .into_any_element()
}

fn render_modal_action_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    icon_glyph: Option<&'static [u8]>,
    primary: bool,
    bt: &BezelTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let bg = if primary {
        bt.accent.opacity(0.18)
    } else {
        bt.surface_raised
    };
    let border = if primary {
        bt.accent.opacity(0.45)
    } else {
        bt.border
    };
    let hover_bg = if primary {
        bt.accent.opacity(0.28)
    } else {
        bt.surface_raised_hover
    };
    let text_color = if primary { bt.text } else { bt.text_muted };

    div()
        .id(id)
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |event, window, cx| {
            on_click(event, window, cx);
            cx.stop_propagation();
        })
        .when_some(icon_glyph, |el, bytes| {
            el.child(bicons::icon(bytes).size(px(12.0)).text_color(text_color))
        })
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_color)
                .child(label.into()),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 1. Context Window Breakdown Modal
// ---------------------------------------------------------------------------

pub fn render_context_breakdown_modal(
    pane_key: u64,
    breakdown: &ContextBreakdown,
    bt: &BezelTheme,
    on_compact: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let close_backdrop = Rc::clone(&on_close);
    let close_header = Rc::clone(&on_close);
    let close_footer = Rc::clone(&on_close);

    let used_label = format_compact_tokens(breakdown.used_tokens);
    let max_label = format_compact_tokens(breakdown.max_tokens);
    let left_label = format_compact_tokens(breakdown.left_before_compact);
    let used_pct_rounded = if breakdown.used_pct.is_finite() && breakdown.used_pct > 0.0 {
        breakdown.used_pct.round() as u32
    } else {
        0
    };

    // Build proportional multi-color stacked progress bar segments.
    let mut bar_segments: Vec<AnyElement> = Vec::new();
    let mut acc_frac = 0.0f32;
    if breakdown.max_tokens > 0 {
        for slice in &breakdown.slices {
            if slice.tokens == 0 || is_free_slice_role(slice.color_role) {
                continue;
            }
            let raw_frac = (slice.tokens as f32 / breakdown.max_tokens as f32).clamp(0.0, 1.0);
            let remaining = (1.0 - acc_frac).max(0.0);
            let seg = raw_frac.min(remaining);
            if seg <= 0.0005 {
                continue;
            }
            acc_frac += seg;
            let seg_color = context_slice_color(slice.color_role, bt);
            bar_segments.push(
                div()
                    .h_full()
                    .w(relative(seg))
                    .bg(seg_color)
                    .into_any_element(),
            );
        }
    }

    // Build itemized category rows + indented tool-output child rows.
    let hover_bg = bt.element_hover;
    let mut slice_rows: Vec<AnyElement> = Vec::new();
    for (idx, slice) in breakdown.slices.iter().enumerate() {
        slice_rows.push(render_context_slice_row(
            pane_key, idx, slice, hover_bg, bt,
        ));
        for (child_idx, child) in slice.children.iter().enumerate() {
            slice_rows.push(render_context_child_row(
                pane_key, idx, child_idx, child, hover_bg, bt,
            ));
        }
    }

    let card = div()
        .id(("pi-ctx-card", pane_key))
        .w(px(540.0))
        .max_w_full()
        .max_h(px(620.0))
        .rounded(px(14.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border_strong)
        .shadow(modal_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        // Header
        .child(
            div()
                .w_full()
                .h(px(44.0))
                .px(px(18.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .flex_shrink_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .whitespace_nowrap()
                                .child("Context · "),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(SharedString::from(breakdown.model_label.clone())),
                        ),
                )
                .child(render_close_icon_button(
                    ("pi-ctx-close-x", pane_key),
                    bt,
                    close_header,
                )),
        )
        // Hero usage readout + stacked progress bar
        .child(
            div()
                .w_full()
                .px(px(18.0))
                .pt(px(16.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(11.0))
                .flex_shrink_0()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .text_size(px(24.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(bt.text)
                                        .child(SharedString::from(used_label)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(bt.text_muted)
                                        .child(SharedString::from(format!(
                                            "of {max_label} tokens · {used_pct_rounded}%"
                                        ))),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .whitespace_nowrap()
                                .child(SharedString::from(breakdown.auto_compact_label.as_ref().map_or_else(
                                    || "Auto-compaction off".to_string(),
                                    |label| format!("{left_label} left before auto-compaction at {label}"),
                                ))),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(8.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_row()
                        .children(bar_segments),
                ),
        )
        // Scrollable itemized breakdown table
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(px(10.0))
                .pb(px(10.0))
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("pi-ctx-vp-{pane_key}")),
                        div()
                            .id(("pi-ctx-list", pane_key))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .children(slice_rows),
                        Axis::Vertical,
                    )
                    .fill(),
                ),
        )
        // Footer
        .child(
            div()
                .w_full()
                .px(px(18.0))
                .py(px(11.0))
                .bg(bt.band)
                .border_t_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .flex_shrink_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child(
                            "Category totals split Used by estimated share; entries may be approximate.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(render_modal_action_button(
                            ("pi-ctx-compact", pane_key),
                            "Compact",
                            Some(glyph::Minimize2),
                            true,
                            bt,
                            on_compact,
                        ))
                        .child(render_modal_action_button(
                            ("pi-ctx-close-btn", pane_key),
                            "Close",
                            None,
                            false,
                            bt,
                            move |event, window, cx| close_footer(event, window, cx),
                        )),
                ),
        );

    div()
        .id(("pi-ctx-backdrop", pane_key))
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_click(move |event, window, cx| {
            close_backdrop(event, window, cx);
            cx.stop_propagation();
        })
        .child(card)
        .into_any_element()
}

fn render_context_slice_row(
    pane_key: u64,
    idx: usize,
    slice: &ContextSlice,
    hover_bg: Hsla,
    bt: &BezelTheme,
) -> AnyElement {
    let dot_color = context_slice_color(slice.color_role, bt);
    let is_muted_row = slice.tokens == 0 || is_free_slice_role(slice.color_role);
    let metric = format!(
        "{} · {}",
        format_compact_tokens(slice.tokens),
        format_slice_percent(slice.percent)
    );

    div()
        .id(("pi-ctx-row", pane_key.wrapping_mul(131).wrapping_add(idx as u64)))
        .w_full()
        .px(px(10.0))
        .py(px(6.5))
        .rounded(px(7.0))
        .hover(move |s| s.bg(hover_bg))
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
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(2.0))
                        .flex_shrink_0()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(if is_muted_row { bt.text_muted } else { bt.text })
                        .truncate()
                        .child(SharedString::from(slice.label.clone())),
                ),
        )
        .child(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.5))
                .text_color(if slice.tokens == 0 {
                    bt.text_faint
                } else {
                    bt.text_muted
                })
                .whitespace_nowrap()
                .flex_shrink_0()
                .child(SharedString::from(metric)),
        )
        .into_any_element()
}

fn render_context_child_row(
    pane_key: u64,
    parent_idx: usize,
    child_idx: usize,
    child: &ContextSlice,
    hover_bg: Hsla,
    bt: &BezelTheme,
) -> AnyElement {
    let dot_color = context_slice_color(child.color_role, bt).opacity(0.65);
    let row_key = pane_key
        .wrapping_mul(1_009)
        .wrapping_add((parent_idx as u64).wrapping_mul(67))
        .wrapping_add(child_idx as u64);
    let metric = format!(
        "{} · {}",
        format_compact_tokens(child.tokens),
        format_slice_percent(child.percent)
    );

    div()
        .id(("pi-ctx-child", row_key))
        .w_full()
        .pl(px(26.0))
        .pr(px(10.0))
        .py(px(4.5))
        .rounded(px(6.0))
        .hover(move |s| s.bg(hover_bg))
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
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded(px(1.5))
                        .flex_shrink_0()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(SharedString::from(child.label.clone())),
                ),
        )
        .child(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .text_color(bt.text_faint)
                .whitespace_nowrap()
                .flex_shrink_0()
                .child(SharedString::from(metric)),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 2. Model & Roles Picker
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_model_role_picker(
    pane_key: u64,
    search_input: Entity<TextInput>,
    query: &str,
    models: &[PiAvailableModel],
    models_loading: bool,
    live_discovered: bool,
    provider_filter: Option<&str>,
    selected_index: usize,
    active_model: &str,
    active_provider: &str,
    thinking: PiThinkingLevel,
    bt: &BezelTheme,
    on_provider_filter: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_select_model: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
    on_select_thinking: impl Fn(PiThinkingLevel, &mut Window, &mut App) + Clone + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let close_backdrop = Rc::clone(&on_close);
    let close_header = Rc::clone(&on_close);
    let filtered = filter_available_models(models, query, provider_filter);
    let clamped_selected = if filtered.is_empty() {
        0
    } else {
        selected_index.min(filtered.len() - 1)
    };
    let hover_bg = bt.element_hover;

    // Build dynamic provider rail from the actually available models (All + unique providers)
    let mut unique_providers: Vec<String> = Vec::new();
    for m in models {
        if !unique_providers
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&m.provider))
        {
            unique_providers.push(m.provider.clone());
        }
    }
    let mut rail_entries: Vec<Option<String>> = Vec::with_capacity(unique_providers.len() + 1);
    rail_entries.push(None);
    for prov in unique_providers {
        rail_entries.push(Some(prov));
    }

    let provider_buttons: Vec<AnyElement> = rail_entries
        .into_iter()
        .enumerate()
        .map(|(idx, prov_opt)| {
            let selected = match (provider_filter, prov_opt.as_deref()) {
                (None, None) => true,
                (Some(cur), Some(cand)) => cur.eq_ignore_ascii_case(cand),
                _ => false,
            };
            let on_filter = on_provider_filter.clone();
            let icon_color = match prov_opt.as_deref() {
                Some(p) => {
                    let base = provider_accent_color(p, bt);
                    if selected { base } else { base.opacity(0.75) }
                }
                None => {
                    if selected {
                        bt.accent
                    } else {
                        bt.text_faint
                    }
                }
            };
            let icon_el: AnyElement = match prov_opt.as_deref() {
                Some(p) => render_provider_brand_icon(p, 14.0, icon_color),
                None => bicons::icon(glyph::Layers)
                    .size(px(13.5))
                    .text_color(icon_color)
                    .into_any_element(),
            };
            let target_prov = prov_opt.clone();

            div()
                .id((
                    "pi-mp-prov",
                    pane_key.wrapping_mul(31).wrapping_add(idx as u64),
                ))
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.5))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| {
                    el.bg(bt.accent.opacity(0.18))
                        .border_1()
                        .border_color(bt.accent.opacity(0.42))
                })
                .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| {
                    on_filter(target_prov.clone(), window, cx);
                    cx.stop_propagation();
                })
                .child(icon_el)
                .into_any_element()
        })
        .collect();

    // Model rows
    let active_model_trimmed = active_model.trim();
    let active_provider_trimmed = active_provider.trim();
    let active_entry = models.iter().find(|m| {
        m.id.eq_ignore_ascii_case(active_model_trimmed)
            && (active_provider_trimmed.is_empty()
                || m.provider.eq_ignore_ascii_case(active_provider_trimmed))
    });
    let slider_levels: Vec<PiThinkingLevel> = active_entry
        .map(|m| m.supported_thinking_levels.clone())
        .filter(|lvls| !lvls.is_empty())
        .unwrap_or_else(|| PiThinkingLevel::ALL.to_vec());

    let model_rows: Vec<AnyElement> = if filtered.is_empty() {
        vec![
            div()
                .w_full()
                .px(px(12.0))
                .py(px(28.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(if models_loading {
                            "Refreshing available models…"
                        } else {
                            "No matching models"
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child("Try @smol, @plan, @task, @vision, or clear the provider filter."),
                )
                .into_any_element(),
        ]
    } else {
        filtered
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let is_active = entry.id.eq_ignore_ascii_case(active_model_trimmed)
                    && (active_provider_trimmed.is_empty()
                        || entry.provider.eq_ignore_ascii_case(active_provider_trimmed));
                let is_selected = idx == clamped_selected;
                let on_pick = on_select_model.clone();
                let model_id = entry.id.clone();
                let provider_id = entry.provider.clone();
                let prov_color = provider_accent_color(&entry.provider, bt);
                let right_metric = entry
                    .speed_score
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format_compact_tokens(entry.context_window));

                let role_badges: Vec<AnyElement> = entry
                    .roles
                    .iter()
                    .take(3)
                    .map(|role| {
                        let badge_text = if is_primary_role(role) {
                            format!("• {role}")
                        } else {
                            role.clone()
                        };
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(if is_active {
                                bt.surface_overlay.opacity(0.65)
                            } else {
                                bt.surface_raised
                            })
                            .border_1()
                            .border_color(bt.border_faint)
                            .text_size(px(10.0))
                            .text_color(if is_primary_role(role) {
                                bt.text_muted
                            } else {
                                bt.text_faint
                            })
                            .whitespace_nowrap()
                            .child(SharedString::from(badge_text))
                            .into_any_element()
                    })
                    .collect();

                div()
                    .id((
                        "pi-mp-row",
                        pane_key.wrapping_mul(137).wrapping_add(idx as u64),
                    ))
                    .w_full()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(is_active, |el| {
                        el.bg(bt.accent.opacity(0.18))
                            .border_1()
                            .border_color(if is_selected {
                                bt.accent.opacity(0.65)
                            } else {
                                bt.accent.opacity(0.32)
                            })
                    })
                    .when(!is_active && is_selected, |el| {
                        el.bg(bt.element_hover)
                            .border_1()
                            .border_color(bt.border_strong.opacity(0.7))
                    })
                    .when(!is_active && !is_selected, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(move |_, window, cx| {
                        on_pick(model_id.clone(), provider_id.clone(), window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(render_provider_brand_icon(&entry.provider, 13.0, prov_color))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(SharedString::from(entry.id.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .overflow_hidden()
                                    .children(role_badges),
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
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child(SharedString::from(right_metric)),
                            )
                            .when(is_active, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(13.0))
                                        .text_color(bt.accent),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    };

    // Bottom Tern-style draggable & clickable glowing Thinking Level slider
    let current_level_idx = slider_levels
        .iter()
        .position(|&lvl| lvl == thinking)
        .unwrap_or_else(|| {
            let cur_pos = PiThinkingLevel::ALL
                .iter()
                .position(|&lvl| lvl == thinking)
                .unwrap_or(0);
            slider_levels
                .iter()
                .enumerate()
                .min_by_key(|(_, lvl)| {
                    let pos = PiThinkingLevel::ALL
                        .iter()
                        .position(|c| c == *lvl)
                        .unwrap_or(0);
                    pos.abs_diff(cur_pos)
                })
                .map(|(i, _)| i)
                .unwrap_or(0)
        });
    let fill_ratio = if slider_levels.len() <= 1 {
        if thinking == PiThinkingLevel::Off {
            0.0
        } else {
            1.0
        }
    } else {
        current_level_idx as f32 / (slider_levels.len() - 1) as f32
    };
    let ember_mode = matches!(thinking, PiThinkingLevel::XHigh | PiThinkingLevel::Max);
    let warm_mode = matches!(thinking, PiThinkingLevel::High);
    let (track_fill_bg, track_highlight_bg, track_border_col, slider_glow_shadow) = match thinking {
        PiThinkingLevel::Off => (
            gpui::transparent_black(),
            gpui::transparent_black(),
            bt.border_faint,
            Vec::new(),
        ),
        PiThinkingLevel::Minimal => (
            rgba(0x64748bcc).into(),
            rgba(0x94a3b855).into(),
            rgba(0x94a3b866).into(),
            Vec::new(),
        ),
        PiThinkingLevel::Low => (
            rgba(0x6366f1cc).into(),
            rgba(0xa5b4fc55).into(),
            rgba(0x818cf880).into(),
            Vec::new(),
        ),
        PiThinkingLevel::Medium => (
            bt.accent.opacity(0.85),
            gpui::white().opacity(0.24),
            bt.accent.opacity(0.65),
            vec![BoxShadow {
                color: bt.accent.opacity(0.28),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(8.0),
                spread_radius: px(0.0),
                inset: false,
            }],
        ),
        PiThinkingLevel::High => (
            rgba(0xd97706ee).into(),
            rgba(0xfde68a66).into(),
            rgba(0xf59e0b99).into(),
            vec![BoxShadow {
                color: rgba(0xf59e0b44).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            }],
        ),
        PiThinkingLevel::XHigh => (
            rgba(0xf97316f2).into(),
            rgba(0xfde04788).into(),
            rgb(0xfb923c).into(),
            vec![BoxShadow {
                color: rgba(0xf9731666).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.5),
                inset: false,
            }],
        ),
        PiThinkingLevel::Max => (
            rgb(0xf97316).into(),
            rgba(0xfef08aa8).into(),
            rgb(0xfdba74).into(),
            vec![BoxShadow {
                color: rgba(0xf9731688).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(14.0),
                spread_radius: px(1.0),
                inset: false,
            }],
        ),
    };

    let track_bounds_cell: Rc<Cell<(f32, f32)>> = Rc::new(Cell::new((0.0, 1.0)));
    let track_bounds_measure = Rc::clone(&track_bounds_cell);
    let track_bounds_click = Rc::clone(&track_bounds_cell);
    let bounds_tracker = canvas(
        move |bounds, _window, _cx| {
            let w = f32::from(bounds.size.width);
            if w > 1.0 {
                track_bounds_measure.set((f32::from(bounds.origin.x), w));
            }
        },
        |_bounds, _, _window, _cx| {},
    )
    .size_full()
    .absolute()
    .top_0()
    .left_0();

    let slider_levels_drag = slider_levels.clone();
    let slider_levels_click = slider_levels.clone();
    let on_drag_think = on_select_thinking.clone();
    let on_track_click_think = on_select_thinking.clone();

    let slider_len = slider_levels.len();
    let track_notch_dots: Vec<AnyElement> = if slider_len > 1 {
        slider_levels
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx > 0 && *idx + 1 < slider_len)
            .map(|(idx, _)| {
                let ratio = thinking_slider_notch_ratio(idx, slider_len);
                let filled = idx <= current_level_idx && thinking != PiThinkingLevel::Off;
                div()
                    .absolute()
                    .top(relative(0.5))
                    .mt(px(-1.5))
                    .left(relative(ratio))
                    .ml(px(-1.5))
                    .size(px(3.0))
                    .rounded_full()
                    .bg(if filled {
                        gpui::white().opacity(0.45)
                    } else {
                        bt.ink(0.18)
                    })
                    .into_any_element()
            })
            .collect()
    } else {
        Vec::new()
    };

    let tick_labels: Vec<AnyElement> = slider_levels
        .iter()
        .enumerate()
        .map(|(idx, &level)| {
            let is_cur = idx == current_level_idx;
            let on_tick = on_select_thinking.clone();
            div()
                .id((
                    "pi-mp-slider-tick",
                    pane_key.wrapping_mul(73).wrapping_add(idx as u64),
                ))
                .px(px(3.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .when(!is_cur, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| {
                    on_tick(level, window, cx);
                    cx.stop_propagation();
                })
                .font_family(bt.font_mono.clone())
                .text_size(px(9.5))
                .font_weight(if is_cur {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_cur {
                    if ember_mode {
                        rgb(0xfb923c).into()
                    } else if warm_mode {
                        rgb(0xfbbf24).into()
                    } else if thinking == PiThinkingLevel::Off {
                        bt.text_muted
                    } else {
                        bt.accent
                    }
                } else {
                    bt.text_faint
                })
                .child(thinking_slider_tick_label(level))
                .into_any_element()
        })
        .collect();

    let thumb_border_col = if ember_mode {
        rgb(0xfdba74).into()
    } else if warm_mode {
        rgb(0xfde68a).into()
    } else if thinking == PiThinkingLevel::Off {
        bt.border_strong
    } else {
        bt.accent
    };
    let thumb_fill_col = if thinking == PiThinkingLevel::Off {
        bt.surface_overlay
    } else {
        gpui::white()
    };

    let slider_provider_label = if active_provider_trimmed.is_empty() {
        "pi"
    } else {
        active_provider_trimmed
    };
    let thinking_slider_bar = div()
        .w_full()
        .px(px(12.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .border_t_1()
        .border_color(bt.border_faint)
        .bg(bt.band)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(5.0))
        // Compact header row: Brain + Thinking label + frosted active badge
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
                        .gap(px(5.5))
                        .child(
                            bicons::icon(glyph::Brain)
                                .size(px(13.0))
                                .flex_none()
                                .text_color(if ember_mode {
                                    rgb(0xfb923c).into()
                                } else if warm_mode {
                                    rgb(0xfbbf24).into()
                                } else if thinking != PiThinkingLevel::Off {
                                    bt.accent
                                } else {
                                    bt.text_faint
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .child("Thinking"),
                        ),
                )
                .child(
                    div()
                        .h(px(19.0))
                        .px(px(8.0))
                        .rounded_full()
                        .bg(if bt.appearance.is_dark() {
                            rgba(0x141219cc).into()
                        } else {
                            bt.surface_overlay.opacity(0.88)
                        })
                        .border_1()
                        .border_color(if ember_mode {
                            rgba(0xfdba7466).into()
                        } else if warm_mode {
                            rgba(0xfbbf2455).into()
                        } else {
                            bt.border_faint
                        })
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(ember_mode || warm_mode, |el| {
                            el.child(
                                bicons::icon(glyph::Flame)
                                    .size(px(10.5))
                                    .text_color(if ember_mode {
                                        rgb(0xfb923c)
                                    } else {
                                        rgb(0xfbbf24)
                                    }),
                            )
                        })
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if ember_mode {
                                    if bt.appearance.is_dark() {
                                        rgb(0xfef3c7).into()
                                    } else {
                                        rgb(0x9a3412).into()
                                    }
                                } else {
                                    bt.text
                                })
                                .child(thinking_slider_label(thinking)),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(9.5))
                                .text_color(bt.text_faint)
                                .child(format!("· {slider_provider_label}")),
                        ),
                ),
        )
        // Interactive drag + click track with glowing fill & crisp circular thumb
        .child(
            div()
                .id(("pi-mp-think-slider", pane_key))
                .w_full()
                .h(px(20.0))
                .relative()
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .items_center()
                .on_drag(ThinkingSliderDrag { pane_key }, |_, _, _, cx| {
                    cx.new(|_| Empty)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    move |event: &MouseDownEvent, window, cx| {
                        let (origin_x, width) = track_bounds_click.get();
                        if width > 1.0 {
                            let rel_x = f32::from(event.position.x) - origin_x;
                            let ratio = (rel_x / width).clamp(0.0, 1.0);
                            let next =
                                thinking_level_for_slider_ratio(&slider_levels_click, ratio);
                            on_track_click_think(next, window, cx);
                        }
                    },
                )
                .on_drag_move::<ThinkingSliderDrag>(
                    move |event: &DragMoveEvent<ThinkingSliderDrag>, window, cx| {
                        if event.drag(cx).pane_key != pane_key {
                            return;
                        }
                        let width = f32::from(event.bounds.size.width).max(1.0);
                        let rel_x = f32::from(event.event.position.x - event.bounds.origin.x);
                        let ratio = (rel_x / width).clamp(0.0, 1.0);
                        let next = thinking_level_for_slider_ratio(&slider_levels_drag, ratio);
                        on_drag_think(next, window, cx);
                    },
                )
                .child(bounds_tracker)
                // Recessed rail + glowing fill + notch indicators
                .child(
                    div()
                        .w_full()
                        .h(px(7.0))
                        .rounded_full()
                        .relative()
                        .overflow_hidden()
                        .bg(bt.surface)
                        .border_1()
                        .border_color(track_border_col)
                        .when(!slider_glow_shadow.is_empty(), |el| {
                            el.shadow(slider_glow_shadow)
                        })
                        .when(fill_ratio > 0.005, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(relative(fill_ratio.clamp(0.04, 1.0)))
                                    .rounded_full()
                                    .bg(track_fill_bg)
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(3.0))
                                            .rounded_full()
                                            .bg(track_highlight_bg),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(5.5))
                                .right(px(5.5))
                                .children(track_notch_dots),
                        ),
                )
                // Crisp circular thumb positioned cleanly within [0%, 100%]
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(6.5))
                        .right(px(6.5))
                        .child(
                            div()
                                .absolute()
                                .top(px(3.5))
                                .left(relative(fill_ratio.clamp(0.0, 1.0)))
                                .ml(px(-6.5))
                                .size(px(13.0))
                                .rounded_full()
                                .bg(thumb_fill_col)
                                .border_2()
                                .border_color(thumb_border_col)
                                .shadow(vec![BoxShadow {
                                    color: if ember_mode {
                                        rgba(0xf9731688).into()
                                    } else if warm_mode {
                                        rgba(0xf59e0b66).into()
                                    } else if thinking != PiThinkingLevel::Off {
                                        bt.accent.opacity(0.45)
                                    } else {
                                        rgba(0x00000044).into()
                                    },
                                    offset: point(px(0.0), px(1.0)),
                                    blur_radius: px(6.0),
                                    spread_radius: px(0.0),
                                    inset: false,
                                }]),
                        ),
                ),
        )
        // Clickable discrete level tick labels
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .children(tick_labels),
        );

    let count_badge = if models_loading {
        "Sync…".to_string()
    } else if live_discovered {
        format!("Live · {}", filtered.len())
    } else {
        format!("Int · {}", filtered.len())
    };

    let card = div()
        .id(("pi-mp-card", pane_key))
        .w(px(440.0))
        .max_w_full()
        .max_h(px(450.0))
        .rounded(px(13.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border_strong)
        .shadow(modal_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        // Top search row with live count & Refresh button
        .child(
            div()
                .w_full()
                .h(px(40.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    bicons::icon(glyph::Search)
                        .size(px(13.5))
                        .text_color(bt.text_faint),
                )
                .child(div().flex_1().min_w_0().child(search_input))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(if live_discovered {
                            bt.text_muted
                        } else {
                            bt.text_faint
                        })
                        .flex_shrink_0()
                        .child(SharedString::from(count_badge)),
                )
                .child(
                    div()
                        .id(("pi-mp-refresh", pane_key))
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |ev, window, cx| {
                            on_refresh(ev, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::RefreshCw)
                                .size(px(12.0))
                                .text_color(if models_loading {
                                    bt.accent
                                } else {
                                    bt.text_muted
                                }),
                        ),
                )
                .child(render_close_icon_button(
                    ("pi-mp-close-x", pane_key),
                    bt,
                    close_header,
                )),
        )
        // Body: 2 columns (left provider icon rail + right scrollable model list)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_row()
                // Left provider rail
                .child(
                    div()
                        .w(px(36.0))
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(bt.border_faint)
                        .py(px(7.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .children(provider_buttons),
                )
                // Right model list
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .pt(px(8.0))
                                .pb(px(4.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.text_faint)
                                                .child(if live_discovered {
                                                    "Available"
                                                } else {
                                                    "Models"
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_faint)
                                                .child(SharedString::from(
                                                    filtered.len().to_string(),
                                                )),
                                        ),
                                )
                                .when_some(provider_filter, |el, prov| {
                                    el.child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(provider_accent_color(prov, bt))
                                            .child(SharedString::from(prov.to_string())),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .px(px(6.0))
                                .pb(px(6.0))
                                .flex()
                                .flex_col()
                                .child(
                                    scroll::Viewport::new(
                                        SharedString::from(format!("pi-mp-vp-{pane_key}")),
                                        div()
                                            .id(("pi-mp-list", pane_key))
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .children(model_rows),
                                        Axis::Vertical,
                                    )
                                    .fill(),
                                ),
                        ),
                ),
        )
        // Bottom glowing draggable thinking level slider
        .child(thinking_slider_bar);

    div()
        .id(("pi-mp-overlay", pane_key))
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_end()
        .justify_start()
        .pb(px(62.0))
        .pl(px(16.0))
        .pr(px(16.0))
        .on_click(move |event, window, cx| {
            close_backdrop(event, window, cx);
            cx.stop_propagation();
        })
        .child(card)
        .into_any_element()
}

/// Collects unique provider IDs from `models` in discovery order (case-insensitive deduplication),
/// prefixed with `None` representing the "All providers" rail slot.
pub fn collect_provider_rail_entries(models: &[PiAvailableModel]) -> Vec<Option<String>> {
    let mut unique_providers: Vec<String> = Vec::new();
    for m in models {
        let trimmed = m.provider.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !unique_providers
            .iter()
            .any(|p| p.eq_ignore_ascii_case(trimmed))
        {
            unique_providers.push(trimmed.to_string());
        }
    }
    let mut rail_entries: Vec<Option<String>> = Vec::with_capacity(unique_providers.len() + 1);
    rail_entries.push(None);
    for prov in unique_providers {
        rail_entries.push(Some(prov));
    }
    rail_entries
}

fn role_badge_dot_color(role: &str) -> Option<Hsla> {
    match role.trim().to_ascii_lowercase().as_str() {
        "default" => Some(rgb(0x60a5fa).into()),
        "task" => Some(rgb(0x34d399).into()),
        "subagent" => Some(rgb(0xa78bfa).into()),
        "vision" => Some(rgb(0xf472b6).into()),
        "commit" => Some(rgb(0xfb923c).into()),
        "tiny" => Some(rgb(0x22d3ee).into()),
        _ => None,
    }
}

fn thinking_popover_short_label(level: PiThinkingLevel) -> &'static str {
    match level {
        PiThinkingLevel::Off => "off",
        PiThinkingLevel::Minimal => "min",
        PiThinkingLevel::Low => "low",
        PiThinkingLevel::Medium => "med",
        PiThinkingLevel::High => "high",
        PiThinkingLevel::XHigh => "xhigh",
        PiThinkingLevel::Max => "max",
    }
}

/// Renders Tern's anchored Model Picker Popover directly above the composer's model pill
/// via `bezel::ui::popover::anchored_menu_above`:
/// - Left vertical provider icon rail (`All` + authentic monochrome brand SVGs per discovered provider)
/// - Compact `Search, @ for roles…` header with refresh & close buttons
/// - Scrollable model list with colored role pills (`• default`, `• task`, `• subagent`, etc.) and right-aligned context window readouts
/// - Bottom docked glowing fiery Thinking Level drag+click slider
#[allow(clippy::too_many_arguments)]
pub fn render_anchored_model_picker_popover(
    pane_key: u64,
    search_input: Entity<TextInput>,
    query: &str,
    models: &[PiAvailableModel],
    models_loading: bool,
    live_discovered: bool,
    provider_filter: Option<&str>,
    selected_index: usize,
    active_model: &str,
    active_provider: &str,
    thinking: PiThinkingLevel,
    bt: &BezelTheme,
    on_provider_filter: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_select_model: impl Fn(String, String, &mut Window, &mut App) + Clone + 'static,
    on_select_thinking: impl Fn(PiThinkingLevel, &mut Window, &mut App) + Clone + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let filtered = filter_available_models(models, query, provider_filter);
    let clamped_selected = if filtered.is_empty() {
        0
    } else {
        selected_index.min(filtered.len() - 1)
    };
    let hover_bg = bt.element_hover;

    let rail_entries = collect_provider_rail_entries(models);
    let all_selected = provider_filter.is_none();
    let on_filter_all = on_provider_filter.clone();

    let provider_rail_buttons: Vec<AnyElement> = rail_entries
        .into_iter()
        .skip(1)
        .enumerate()
        .filter_map(|(idx, prov_opt)| {
            let prov = prov_opt?;
            let selected = provider_filter
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&prov));
            let on_filter = on_provider_filter.clone();
            let base_color = provider_accent_color(&prov, bt);
            let icon_color = if selected {
                base_color
            } else {
                base_color.opacity(0.76)
            };
            let target_prov = prov.clone();
            let prov_tip = pi_provider_display_name(&prov);

            Some(
                div()
                    .id((
                        "pi-amp-prov",
                        pane_key.wrapping_mul(37).wrapping_add(idx as u64),
                    ))
                    .size(px(28.0))
                    .rounded(px(7.0))
                    .flex_none()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(selected, |el| {
                        el.bg(bt.accent.opacity(0.20))
                            .border_1()
                            .border_color(bt.accent.opacity(0.50))
                    })
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(move |window, cx| Tooltip::text(prov_tip.clone(), window, cx))
                    .on_click(move |_, window, cx| {
                        on_filter(Some(target_prov.clone()), window, cx);
                        cx.stop_propagation();
                    })
                    .child(render_provider_brand_icon(&prov, 15.0, icon_color))
                    .into_any_element(),
            )
        })
        .collect();

    let active_model_trimmed = active_model.trim();
    let active_provider_trimmed = active_provider.trim();
    let active_entry = models.iter().find(|m| {
        m.id.eq_ignore_ascii_case(active_model_trimmed)
            && (active_provider_trimmed.is_empty()
                || m.provider.eq_ignore_ascii_case(active_provider_trimmed))
    });
    let slider_levels: Vec<PiThinkingLevel> = active_entry
        .map(|m| m.supported_thinking_levels.clone())
        .filter(|lvls| !lvls.is_empty())
        .unwrap_or_else(|| PiThinkingLevel::ALL.to_vec());

    let model_rows: Vec<AnyElement> = if filtered.is_empty() {
        vec![
            div()
                .w_full()
                .px(px(12.0))
                .py(px(28.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(if models_loading {
                            "Refreshing available models…"
                        } else {
                            "No matching models"
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child("Try @default, @task, @plan, @smol, or clear the provider filter."),
                )
                .into_any_element(),
        ]
    } else {
        filtered
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let is_active = entry.id.eq_ignore_ascii_case(active_model_trimmed)
                    && (active_provider_trimmed.is_empty()
                        || entry.provider.eq_ignore_ascii_case(active_provider_trimmed));
                let is_selected = idx == clamped_selected;
                let on_pick = on_select_model.clone();
                let model_id = entry.id.clone();
                let provider_id = entry.provider.clone();
                let prov_color = provider_accent_color(&entry.provider, bt);
                let context_readout = format_compact_tokens(entry.context_window);

                let role_badges: Vec<AnyElement> = entry
                    .roles
                    .iter()
                    .take(4)
                    .map(|role| {
                        let dot_color = role_badge_dot_color(role);
                        div()
                            .px(px(5.5))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(if is_active {
                                bt.surface_overlay.opacity(0.72)
                            } else {
                                bt.surface_raised
                            })
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .when_some(dot_color, |el, dot| {
                                el.child(
                                    div()
                                        .size(px(4.5))
                                        .rounded_full()
                                        .flex_none()
                                        .bg(dot),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(if dot_color.is_some() {
                                        bt.text_muted
                                    } else {
                                        bt.text_faint
                                    })
                                    .whitespace_nowrap()
                                    .child(SharedString::from(role.clone())),
                            )
                            .into_any_element()
                    })
                    .collect();

                div()
                    .id((
                        "pi-amp-row",
                        pane_key.wrapping_mul(149).wrapping_add(idx as u64),
                    ))
                    .w_full()
                    .h(px(34.0))
                    .px(px(9.0))
                    .rounded(px(7.5))
                    .cursor_pointer()
                    .when(is_active, |el| {
                        el.bg(bt.accent.opacity(0.20))
                            .border_1()
                            .border_color(if is_selected {
                                bt.accent.opacity(0.68)
                            } else {
                                bt.accent.opacity(0.36)
                            })
                    })
                    .when(!is_active && is_selected, |el| {
                        el.bg(bt.element_hover)
                            .border_1()
                            .border_color(bt.border_strong.opacity(0.72))
                    })
                    .when(!is_active && !is_selected, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(move |_, window, cx| {
                        on_pick(model_id.clone(), provider_id.clone(), window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.5))
                            .overflow_hidden()
                            .child(render_provider_brand_icon(&entry.provider, 14.0, prov_color))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(SharedString::from(entry.id.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .overflow_hidden()
                                    .children(role_badges),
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
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(SharedString::from(context_readout)),
                            )
                            .when(is_active, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(13.0))
                                        .text_color(bt.accent),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    };

    // Bottom docked Tern fiery thinking level slider (click + drag)
    let current_level_idx = slider_levels
        .iter()
        .position(|&lvl| lvl == thinking)
        .unwrap_or_else(|| {
            let cur_pos = PiThinkingLevel::ALL
                .iter()
                .position(|&lvl| lvl == thinking)
                .unwrap_or(0);
            slider_levels
                .iter()
                .enumerate()
                .min_by_key(|(_, lvl)| {
                    let pos = PiThinkingLevel::ALL
                        .iter()
                        .position(|c| c == *lvl)
                        .unwrap_or(0);
                    pos.abs_diff(cur_pos)
                })
                .map(|(i, _)| i)
                .unwrap_or(0)
        });
    let fill_ratio = if slider_levels.len() <= 1 {
        if thinking == PiThinkingLevel::Off {
            0.0
        } else {
            1.0
        }
    } else {
        current_level_idx as f32 / (slider_levels.len() - 1) as f32
    };
    let ember_mode = matches!(thinking, PiThinkingLevel::XHigh | PiThinkingLevel::Max);
    let warm_mode = matches!(thinking, PiThinkingLevel::High);
    let purple_mode = matches!(thinking, PiThinkingLevel::Medium | PiThinkingLevel::Low);

    let (
        bar_base_bg,
        bar_mid_glow,
        bar_top_sheen,
        bar_border_col,
        bar_shadow,
        rail_bottom_icon,
        rail_bottom_color,
    ): (Hsla, Hsla, Hsla, Hsla, Vec<BoxShadow>, &'static [u8], Hsla) = match thinking {
        PiThinkingLevel::Off => (
            gpui::transparent_black(),
            gpui::transparent_black(),
            gpui::transparent_black(),
            bt.border_faint,
            Vec::new(),
            glyph::Brain,
            bt.text_faint,
        ),
        PiThinkingLevel::Minimal => (
            rgba(0x475569dd).into(),
            rgba(0x64748b88).into(),
            rgba(0x94a3b844).into(),
            rgba(0x94a3b866).into(),
            Vec::new(),
            glyph::Brain,
            rgb(0x94a3b8).into(),
        ),
        PiThinkingLevel::Low => (
            rgba(0x4f46e5e0).into(),
            rgba(0x818cf888).into(),
            rgba(0xc7d2fe55).into(),
            rgba(0x818cf888).into(),
            vec![BoxShadow {
                color: rgba(0x6366f144).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(9.0),
                spread_radius: px(0.0),
                inset: false,
            }],
            glyph::Brain,
            rgb(0x818cf8).into(),
        ),
        PiThinkingLevel::Medium => (
            rgba(0x7c3aedeb).into(),
            rgba(0xa855f799).into(),
            rgba(0xe9d5ff66).into(),
            rgba(0xa855f799).into(),
            vec![BoxShadow {
                color: rgba(0x8b5cf655).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(11.0),
                spread_radius: px(0.0),
                inset: false,
            }],
            glyph::Sparkles,
            rgb(0xc084fc).into(),
        ),
        PiThinkingLevel::High => (
            rgba(0xd97706f2).into(),
            rgba(0xf59e0bcc).into(),
            rgba(0xfef08a80).into(),
            rgba(0xfbbf24aa).into(),
            vec![BoxShadow {
                color: rgba(0xf59e0b66).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.5),
                inset: false,
            }],
            glyph::Zap,
            rgb(0xfbbf24).into(),
        ),
        PiThinkingLevel::XHigh => (
            rgba(0xea580cf5).into(),
            rgba(0xf97316dd).into(),
            rgba(0xfde04799).into(),
            rgb(0xfb923c).into(),
            vec![BoxShadow {
                color: rgba(0xf9731680).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(14.0),
                spread_radius: px(0.5),
                inset: false,
            }],
            glyph::Flame,
            rgb(0xfb923c).into(),
        ),
        PiThinkingLevel::Max => (
            rgb(0xea580c).into(),
            rgba(0xfb923cee).into(),
            rgba(0xfef08abb).into(),
            rgb(0xfdba74).into(),
            vec![BoxShadow {
                color: rgba(0xf9731699).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(16.0),
                spread_radius: px(1.0),
                inset: false,
            }],
            glyph::Flame,
            rgb(0xf97316).into(),
        ),
    };

    let track_bounds_cell: Rc<Cell<(f32, f32)>> = Rc::new(Cell::new((0.0, 1.0)));
    let track_bounds_measure = Rc::clone(&track_bounds_cell);
    let track_bounds_click = Rc::clone(&track_bounds_cell);
    let bounds_tracker = canvas(
        move |bounds, _window, _cx| {
            let w = f32::from(bounds.size.width);
            if w > 1.0 {
                track_bounds_measure.set((f32::from(bounds.origin.x), w));
            }
        },
        |_bounds, _, _window, _cx| {},
    )
    .size_full()
    .absolute()
    .top_0()
    .left_0();

    let slider_levels_drag = slider_levels.clone();
    let slider_levels_click = slider_levels.clone();
    let on_drag_think = on_select_thinking.clone();
    let on_click_think = on_select_thinking;

    let slider_len = slider_levels.len();
    let notch_ticks: Vec<AnyElement> = if slider_len > 1 {
        slider_levels
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx > 0 && *idx + 1 < slider_len)
            .map(|(idx, _)| {
                let ratio = thinking_slider_notch_ratio(idx, slider_len);
                let filled = idx <= current_level_idx && thinking != PiThinkingLevel::Off;
                div()
                    .absolute()
                    .top(relative(0.5))
                    .mt(px(-2.0))
                    .left(relative(ratio))
                    .ml(px(-1.0))
                    .w(px(2.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(if filled {
                        gpui::white().opacity(0.45)
                    } else {
                        bt.ink(0.18)
                    })
                    .into_any_element()
            })
            .collect()
    } else {
        Vec::new()
    };

    let slider_provider_label = if active_provider_trimmed.is_empty() {
        "pi"
    } else {
        active_provider_trimmed
    };

    let fiery_thinking_bar = div()
        .w_full()
        .h(px(46.0))
        .px(px(10.0))
        .border_t_1()
        .border_color(bt.border_faint)
        .bg(bt.band)
        .flex_shrink_0()
        .flex()
        .items_center()
        .child(
            div()
                .id(("pi-amp-think-slider", pane_key))
                .w_full()
                .h(px(26.0))
                .rounded_full()
                .relative()
                .overflow_hidden()
                .cursor(CursorStyle::ResizeLeftRight)
                .bg(bt.surface)
                .border_1()
                .border_color(bar_border_col)
                .when(!bar_shadow.is_empty(), |el| el.shadow(bar_shadow))
                .flex()
                .items_center()
                .justify_center()
                .on_drag(ThinkingSliderDrag { pane_key }, |_, _, _, cx| {
                    cx.new(|_| Empty)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    move |event: &MouseDownEvent, window, cx| {
                        let (origin_x, width) = track_bounds_click.get();
                        if width > 1.0 {
                            let rel_x = f32::from(event.position.x) - origin_x;
                            let ratio = (rel_x / width).clamp(0.0, 1.0);
                            let next =
                                thinking_level_for_slider_ratio(&slider_levels_click, ratio);
                            on_click_think(next, window, cx);
                        }
                        cx.stop_propagation();
                    },
                )
                .on_drag_move::<ThinkingSliderDrag>(
                    move |event: &DragMoveEvent<ThinkingSliderDrag>, window, cx| {
                        if event.drag(cx).pane_key != pane_key {
                            return;
                        }
                        let width = f32::from(event.bounds.size.width).max(1.0);
                        let rel_x = f32::from(event.event.position.x - event.bounds.origin.x);
                        let ratio = (rel_x / width).clamp(0.0, 1.0);
                        let next = thinking_level_for_slider_ratio(&slider_levels_drag, ratio);
                        on_drag_think(next, window, cx);
                    },
                )
                .child(bounds_tracker)
                // Glowing fiery/purple fill bar
                .when(fill_ratio > 0.005, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(relative(fill_ratio.clamp(0.06, 1.0)))
                            .rounded_full()
                            .bg(bar_base_bg)
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .bottom(px(3.0))
                                    .left(px(4.0))
                                    .right(px(4.0))
                                    .rounded_full()
                                    .bg(bar_mid_glow),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(9.0))
                                    .rounded_full()
                                    .bg(bar_top_sheen),
                            ),
                    )
                })
                // Subtle discrete notch ticks
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(12.0))
                        .right(px(12.0))
                        .children(notch_ticks),
                )
                // Centered dark frosted status badge (`🔥 max · openai-codex`)
                .child(
                    div()
                        .h(px(19.0))
                        .px(px(9.0))
                        .rounded_full()
                        .bg(if bt.appearance.is_dark() {
                            rgba(0x141219db).into()
                        } else {
                            bt.surface_overlay.opacity(0.90)
                        })
                        .border_1()
                        .border_color(if ember_mode {
                            rgba(0xfdba7477).into()
                        } else if warm_mode {
                            rgba(0xfbbf2466).into()
                        } else if purple_mode {
                            rgba(0xc084fc66).into()
                        } else {
                            bt.border_faint
                        })
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .when(ember_mode || warm_mode || purple_mode, |el| {
                            let badge_icon = if ember_mode {
                                glyph::Flame
                            } else if warm_mode {
                                glyph::Zap
                            } else {
                                glyph::Sparkles
                            };
                            let badge_col: Hsla = if ember_mode {
                                rgb(0xfb923c).into()
                            } else if warm_mode {
                                rgb(0xfbbf24).into()
                            } else {
                                rgb(0xc084fc).into()
                            };
                            el.child(bicons::icon(badge_icon).size(px(10.5)).text_color(badge_col))
                        })
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if ember_mode {
                                    if bt.appearance.is_dark() {
                                        rgb(0xfef3c7).into()
                                    } else {
                                        rgb(0x9a3412).into()
                                    }
                                } else {
                                    bt.text
                                })
                                .child(thinking_popover_short_label(thinking)),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(9.5))
                                .text_color(bt.text_faint)
                                .child(format!("· {slider_provider_label}")),
                        ),
                ),
        );

    let source_badge = if models_loading {
        "Sync…".to_string()
    } else if live_discovered {
        "Live".to_string()
    } else {
        "Int".to_string()
    };

    let close_x = on_close.clone();
    let close_out = on_close;

    // Definite adaptive height guarantees `scroll::Viewport::fill()` never collapses inside `anchored_menu_above`.
    let rows_height = if filtered.is_empty() {
        96.0
    } else {
        (filtered.len() as f32) * 36.0 + 10.0
    };
    let card_h = (rows_height + 120.0).clamp(256.0, 440.0);

    let card = div()
        .id(("pi-amp-card", pane_key))
        .w(px(452.0))
        .h(px(card_h))
        .max_h(px(440.0))
        .rounded(px(14.0))
        .occlude()
        .when(!bt.glass, |el| {
            el.bg(bt.surface_overlay)
                .border_1()
                .border_color(bt.border_strong)
                .shadow(modal_shadows())
        })
        .overflow_hidden()
        .flex()
        .flex_row()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(move |_, window, cx| {
            close_out(window, cx);
        })
        // Left vertical provider icon rail (40px wide)
        .child(
            div()
                .w(px(40.0))
                .h_full()
                .flex_shrink_0()
                .border_r_1()
                .border_color(bt.border_faint)
                .bg(bt.surface)
                .flex()
                .flex_col()
                // Top-left "All" icon aligned with search header
                .child(
                    div()
                        .w_full()
                        .h(px(40.0))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id(("pi-amp-prov-all", pane_key))
                                .size(px(28.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(all_selected, |el| {
                                    el.bg(bt.accent.opacity(0.20))
                                        .border_1()
                                        .border_color(bt.accent.opacity(0.50))
                                })
                                .when(!all_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                                .tooltip(|window, cx| Tooltip::text("All providers", window, cx))
                                .on_click(move |_, window, cx| {
                                    on_filter_all(None, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::LayoutGrid)
                                        .size(px(14.0))
                                        .text_color(if all_selected {
                                            bt.accent
                                        } else {
                                            bt.text_muted
                                        }),
                                ),
                        ),
                )
                // Discovered providers rail (scrollable if many providers exist)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            scroll::Viewport::new(
                                SharedString::from(format!("pi-amp-rail-vp-{pane_key}")),
                                div()
                                    .id(("pi-amp-rail-list", pane_key))
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .py(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(provider_rail_buttons),
                                Axis::Vertical,
                            )
                            .fill(),
                        ),
                )
                // Bottom-left thinking status emblem aligned with fiery thinking slider
                .child(
                    div()
                        .w_full()
                        .h(px(46.0))
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(bt.border_faint)
                        .bg(bt.band)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            bicons::icon(rail_bottom_icon)
                                .size(px(14.5))
                                .text_color(rail_bottom_color),
                        ),
                ),
        )
        // Right main column: search header + scrollable model list + docked fiery thinking bar
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                // Compact top search bar
                .child(
                    div()
                        .w_full()
                        .h(px(40.0))
                        .px(px(11.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .flex_shrink_0()
                        .child(
                            bicons::icon(glyph::Search)
                                .size(px(13.5))
                                .flex_none()
                                .text_color(bt.text_faint),
                        )
                        .child(div().flex_1().min_w_0().child(search_input))
                        .child(
                            div()
                                .px(px(5.5))
                                .py(px(1.5))
                                .rounded(px(4.5))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(if live_discovered {
                                    bt.text_muted
                                } else {
                                    bt.text_faint
                                })
                                .flex_shrink_0()
                                .child(SharedString::from(source_badge)),
                        )
                        .child(
                            div()
                                .id(("pi-amp-refresh", pane_key))
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |ev, window, cx| {
                                    on_refresh(ev, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::RefreshCw)
                                        .size(px(12.0))
                                        .text_color(if models_loading {
                                            bt.accent
                                        } else {
                                            bt.text_muted
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .id(("pi-amp-close-x", pane_key))
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex_none()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_, window, cx| {
                                    close_x(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(13.0))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                )
                // Section subheader ("Recent 16" + active provider clear chip)
                .child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .pt(px(7.0))
                        .pb(px(4.0))
                        .flex_shrink_0()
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
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text_faint)
                                        .child(if live_discovered {
                                            "Available"
                                        } else {
                                            "Recent"
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(SharedString::from(filtered.len().to_string())),
                                ),
                        )
                        .when_some(provider_filter, |el, prov| {
                            let clear_filter = on_provider_filter.clone();
                            let prov_col = provider_accent_color(prov, bt);
                            el.child(
                                div()
                                    .id(("pi-amp-clear-prov", pane_key))
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .bg(prov_col.opacity(0.14))
                                    .border_1()
                                    .border_color(prov_col.opacity(0.32))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .on_click(move |_, window, cx| {
                                        clear_filter(None, window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(prov_col)
                                            .child(SharedString::from(prov.to_string())),
                                    )
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(9.5))
                                            .text_color(bt.text_faint),
                                    ),
                            )
                        }),
                )
                // Scrollable model rows
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .px(px(6.0))
                        .pb(px(6.0))
                        .flex()
                        .flex_col()
                        .child(
                            scroll::Viewport::new(
                                SharedString::from(format!("pi-amp-vp-{pane_key}")),
                                div()
                                    .id(("pi-amp-list", pane_key))
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .children(model_rows),
                                Axis::Vertical,
                            )
                            .fill(),
                        ),
                )
                // Docked glowing fiery thinking level slider
                .child(fiery_thinking_bar),
        );

    popover::anchored_menu_above(
        SharedString::from(format!("pi-amp-popover-{pane_key}")),
        card.into_any_element(),
        None,
    )
}

// ---------------------------------------------------------------------------
// 2b. Interactive `/provider` Switcher & Status Modal
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_provider_picker_modal(
    pane_key: u64,
    search_input: Entity<TextInput>,
    query: &str,
    providers: &[PiProviderSummary],
    models_loading: bool,
    selected_index: usize,
    bt: &BezelTheme,
    on_select_provider: impl Fn(String, Option<String>, &mut Window, &mut App) + Clone + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_open_model_picker: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_open_provider_settings: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let close_backdrop = Rc::clone(&on_close);
    let close_header = Rc::clone(&on_close);
    let hover_bg = bt.element_hover;

    let filtered = filter_providers(providers, query);
    let clamped_selected = if filtered.is_empty() {
        0
    } else {
        selected_index.min(filtered.len() - 1)
    };
    let connected_count = providers.iter().filter(|p| p.authenticated).count();

    let rows: Vec<AnyElement> = if filtered.is_empty() {
        vec![
            div()
                .w_full()
                .px(px(12.0))
                .py(px(28.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child("No matching providers"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child("Try anthropic, openai, openai-codex, google-vertex, or ollama."),
                )
                .into_any_element(),
        ]
    } else {
        filtered
            .into_iter()
            .enumerate()
            .map(|(idx, prov)| {
                let prov_color = provider_accent_color(&prov.id, bt);
                let is_active = prov.is_active;
                let is_selected = idx == clamped_selected;
                let on_pick = on_select_provider.clone();
                let pid = prov.id.clone();
                let def_model = prov.default_model.clone();
                let model_label = if prov.model_count == 1 {
                    "1 model".to_string()
                } else if prov.model_count > 1 {
                    format!("{} models", prov.model_count)
                } else {
                    "0 models".to_string()
                };
                let status_color = if prov.auth_source == "Connected" {
                    bt.success
                } else if prov.authenticated {
                    bt.accent
                } else {
                    bt.text_faint
                };

                div()
                    .id((
                        "pi-prov-row",
                        pane_key.wrapping_mul(193).wrapping_add(idx as u64),
                    ))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(is_active, |el| {
                        el.bg(bt.accent.opacity(0.18))
                            .border_1()
                            .border_color(if is_selected {
                                bt.accent.opacity(0.65)
                            } else {
                                bt.accent.opacity(0.35)
                            })
                    })
                    .when(!is_active && is_selected, |el| {
                        el.bg(bt.element_hover)
                            .border_1()
                            .border_color(bt.border_strong.opacity(0.7))
                    })
                    .when(!is_active && !is_selected, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(move |_, window, cx| {
                        on_pick(pid.clone(), def_model.clone(), window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .size(px(28.0))
                                    .rounded(px(7.0))
                                    .bg(prov_color.opacity(0.14))
                                    .border_1()
                                    .border_color(prov_color.opacity(0.28))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(render_provider_brand_icon(&prov.id, 15.0, prov_color)),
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
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(SharedString::from(
                                                        prov.display_name.clone(),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .font_family(bt.font_mono.clone())
                                                    .text_size(px(10.5))
                                                    .text_color(bt.text_faint)
                                                    .truncate()
                                                    .child(SharedString::from(prov.id.clone())),
                                            ),
                                    )
                                    .when_some(prov.default_model.as_ref(), |el, model| {
                                        el.child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_muted)
                                                .truncate()
                                                .child(SharedString::from(format!(
                                                    "Default: {model}"
                                                ))),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.5))
                                            .bg(status_color.opacity(0.14))
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(status_color)
                                            .child(SharedString::from(prov.auth_source.clone())),
                                    )
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .child(SharedString::from(model_label)),
                                    ),
                            )
                            .when(is_active, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(13.5))
                                        .text_color(bt.accent),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    };

    let card = div()
        .id(("pi-prov-card", pane_key))
        .w(px(440.0))
        .max_w_full()
        .max_h(px(450.0))
        .rounded(px(13.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border_strong)
        .shadow(modal_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        // Header search & refresh
        .child(
            div()
                .w_full()
                .h(px(40.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    bicons::icon(glyph::Search)
                        .size(px(13.5))
                        .text_color(bt.text_faint),
                )
                .child(div().flex_1().min_w_0().child(search_input))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_muted)
                        .flex_shrink_0()
                        .child(SharedString::from(if models_loading {
                            "Sync…".to_string()
                        } else {
                            format!("{connected_count} live")
                        })),
                )
                .child(
                    div()
                        .id(("pi-prov-refresh", pane_key))
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |ev, window, cx| {
                            on_refresh(ev, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::RefreshCw)
                                .size(px(12.0))
                                .text_color(if models_loading {
                                    bt.accent
                                } else {
                                    bt.text_muted
                                }),
                        ),
                )
                .child(render_close_icon_button(
                    ("pi-prov-close-x", pane_key),
                    bt,
                    close_header,
                )),
        )
        // Scrollable provider list
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(8.0))
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("pi-prov-vp-{pane_key}")),
                        div()
                            .id(("pi-prov-list", pane_key))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .children(rows),
                        Axis::Vertical,
                    )
                    .fill(),
                ),
        )
        // Footer actions
        .child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(bt.border_faint)
                .bg(bt.band)
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id(("pi-prov-jump-models", pane_key))
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .on_click(move |ev, window, cx| {
                            on_open_model_picker(ev, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child("/model"),
                        ),
                )
                .child(
                    div()
                        .id(("pi-prov-open-settings", pane_key))
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border_faint)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .on_click(move |ev, window, cx| {
                            on_open_provider_settings(ev, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            bicons::icon(glyph::Settings2)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Provider Settings"),
                        ),
                ),
        );

    div()
        .id(("pi-prov-overlay", pane_key))
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_end()
        .justify_start()
        .pb(px(62.0))
        .pl(px(16.0))
        .pr(px(16.0))
        .on_click(move |event, window, cx| {
            close_backdrop(event, window, cx);
            cx.stop_propagation();
        })
        .child(card)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 3. Usage & 52-Week Activity Heatmap Modal
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_usage_analytics_modal(
    pane_key: u64,
    report: &UsageAnalyticsReport,
    details_tab: bool,
    updated_label: &str,
    bt: &BezelTheme,
    on_tab_change: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let close_backdrop = Rc::clone(&on_close);
    let close_header = Rc::clone(&on_close);
    let close_footer = Rc::clone(&on_close);

    let on_tab_overview = on_tab_change.clone();
    let on_tab_details = on_tab_change;
    let hover_bg = bt.element_hover;

    let body_content: AnyElement = if details_tab {
        render_usage_details_tab(report, bt)
    } else {
        render_usage_overview_tab(report, bt)
    };

    let card = div()
        .id(("pi-usage-card", pane_key))
        .w(px(680.0))
        .max_w_full()
        .max_h(px(620.0))
        .rounded(px(14.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border_strong)
        .shadow(modal_shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .text_color(bt.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        // Header
        .child(
            div()
                .w_full()
                .h(px(44.0))
                .px(px(18.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bicons::icon(glyph::Activity)
                                .size(px(15.0))
                                .text_color(bt.accent),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child("Usage"),
                        ),
                )
                .child(render_close_icon_button(
                    ("pi-usage-close-x", pane_key),
                    bt,
                    close_header,
                )),
        )
        // Toolbar: Overview | Details segmented toggle + Updated timestamp + Refresh button
        .child(
            div()
                .w_full()
                .px(px(18.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .flex_shrink_0()
                .child(
                    div()
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(bt.surface)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id(("pi-usage-tab-overview", pane_key))
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .when(!details_tab, |el| el.bg(bt.surface_raised))
                                .when(details_tab, |el| el.hover(move |s| s.bg(hover_bg)))
                                .on_click(move |_, window, cx| {
                                    on_tab_overview(false, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if !details_tab {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if !details_tab {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .child("Overview"),
                                ),
                        )
                        .child(
                            div()
                                .id(("pi-usage-tab-details", pane_key))
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .when(details_tab, |el| el.bg(bt.surface_raised))
                                .when(!details_tab, |el| el.hover(move |s| s.bg(hover_bg)))
                                .on_click(move |_, window, cx| {
                                    on_tab_details(true, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if details_tab {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if details_tab {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .child("Details"),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_faint)
                                .child(SharedString::from(format!("Updated {updated_label}"))),
                        )
                        .child(render_modal_action_button(
                            ("pi-usage-refresh", pane_key),
                            "Refresh",
                            Some(glyph::RefreshCw),
                            false,
                            bt,
                            on_refresh,
                        )),
                ),
        )
        // Scrollable tab body
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!(
                            "pi-usage-vp-{pane_key}-{}",
                            if details_tab { "det" } else { "ov" }
                        )),
                        div()
                            .id(("pi-usage-body", pane_key))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .p(px(18.0))
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            .child(body_content),
                        Axis::Vertical,
                    )
                    .fill(),
                ),
        )
        // Footer
        .child(
            div()
                .w_full()
                .px(px(18.0))
                .py(px(11.0))
                .bg(bt.band)
                .border_t_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_end()
                .flex_shrink_0()
                .child(render_modal_action_button(
                    ("pi-usage-close-btn", pane_key),
                    "Close",
                    None,
                    false,
                    bt,
                    move |event, window, cx| close_footer(event, window, cx),
                )),
        );

    div()
        .id(("pi-usage-backdrop", pane_key))
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_click(move |event, window, cx| {
            close_backdrop(event, window, cx);
            cx.stop_propagation();
        })
        .child(card)
        .into_any_element()
}

fn render_usage_overview_tab(report: &UsageAnalyticsReport, bt: &BezelTheme) -> AnyElement {
    let cur_main = if report.current_session_main_cost_usd.is_finite()
        && report.current_session_main_cost_usd > 0.0
    {
        report.current_session_main_cost_usd
    } else {
        0.0
    };
    let cur_sub = if report.current_session_subagent_cost_usd.is_finite()
        && report.current_session_subagent_cost_usd > 0.0
    {
        report.current_session_subagent_cost_usd
    } else {
        0.0
    };
    let cur_total = cur_main + cur_sub;
    let sub_label = if report.current_session_subagent_count > 0 {
        format!(
            "Subagents ({}): ${cur_sub:.2}",
            report.current_session_subagent_count
        )
    } else {
        format!("Subagents: ${cur_sub:.2}")
    };
    let session_cost_strip = div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .bg(bt.surface)
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child("This session"),
                )
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child(format!("${cur_main:.2} (${cur_sub:.2})")),
                ),
        )
        .child(
            div()
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .text_color(bt.text_faint)
                .child(format!("Main: ${cur_main:.2} · {sub_label} · Total: ${cur_total:.2}")),
        );

    // 4 KPI stat cards
    let kpi_row = div()
        .w_full()
        .flex()
        .flex_row()
        .gap(px(10.0))
        .child(render_kpi_card(
            "Tightest quota",
            format!("{}% left", report.tightest_quota_pct),
            report.tightest_provider.clone(),
            None,
            bt,
        ))
        .child(render_kpi_card(
            "Past year",
            format_usd_whole(report.past_year_cost_usd),
            format!("{} requests", format_compact_count(report.past_year_requests)),
            None,
            bt,
        ))
        .child(render_kpi_card(
            "Last 30 days",
            format_usd_whole(report.last_30d_cost_usd),
            format!("{} requests", format_compact_count(report.last_30d_requests)),
            Some(render_30d_sparkline(&report.daily_30d_bars, 16.0, bt)),
            bt,
        ))
        .child(render_kpi_card(
            "Busiest day",
            format_usd_whole(report.busiest_day_cost_usd),
            format!(
                "{} · {} req",
                report.busiest_day_label,
                format_compact_count(report.busiest_day_requests)
            ),
            None,
            bt,
        ));

    // Quotas section
    let quota_rows: Vec<AnyElement> = if report.quotas.is_empty() {
        vec![
            div()
                .w_full()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child("No active provider quota windows recorded yet.")
                .into_any_element(),
        ]
    } else {
        report
            .quotas
            .iter()
            .map(|q| render_quota_row(q, bt))
            .collect()
    };

    let quotas_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child("Quotas"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child(SharedString::from(format!(
                            "{} providers",
                            report.quotas.len()
                        ))),
                ),
        )
        .child(
            div()
                .w_full()
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(9.0))
                .children(quota_rows),
        );

    // 52-week activity heatmap section
    let heatmap_section = render_activity_heatmap_section(report, bt);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(session_cost_strip)
        .child(kpi_row)
        .child(quotas_section)
        .child(heatmap_section)
        .into_any_element()
}

fn render_kpi_card(
    title: &'static str,
    value: String,
    subtitle: String,
    sparkline: Option<AnyElement>,
    bt: &BezelTheme,
) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(bt.surface)
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .flex_col()
        .justify_between()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(bt.text_muted)
                .truncate()
                .child(title),
        )
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(20.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(bt.text)
                        .whitespace_nowrap()
                        .child(SharedString::from(value)),
                )
                .when_some(sparkline, |el, spark| {
                    el.child(div().flex_1().min_w_0().child(spark))
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(bt.text_faint)
                .truncate()
                .child(SharedString::from(subtitle)),
        )
        .into_any_element()
}

fn render_30d_sparkline(bars: &[f32], max_height: f32, bt: &BezelTheme) -> AnyElement {
    let sample_count = 30usize;
    let slice_start = bars.len().saturating_sub(sample_count);
    let pad_zeros = sample_count.saturating_sub(bars.len());
    let mut elements: Vec<AnyElement> = Vec::with_capacity(sample_count);

    for _ in 0..pad_zeros {
        elements.push(
            div()
                .flex_1()
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(heatmap_cell_color(0, bt))
                .into_any_element(),
        );
    }

    for &raw in &bars[slice_start..] {
        let clamped = if raw.is_finite() {
            raw.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bar_h = (2.0 + clamped * (max_height - 2.0)).clamp(2.0, max_height);
        let level = if clamped <= 0.01 {
            0
        } else if clamped < 0.35 {
            2
        } else if clamped < 0.72 {
            3
        } else {
            4
        };
        elements.push(
            div()
                .flex_1()
                .h(px(bar_h))
                .rounded(px(1.0))
                .bg(heatmap_cell_color(level, bt))
                .into_any_element(),
        );
    }

    div()
        .w_full()
        .h(px(max_height))
        .flex()
        .flex_row()
        .items_end()
        .gap(px(1.0))
        .children(elements)
        .into_any_element()
}

fn render_quota_row(quota: &UsageProviderQuota, bt: &BezelTheme) -> AnyElement {
    let status_color = quota_status_color(quota.remaining_pct, bt);
    let fill_frac = (f32::from(quota.remaining_pct) / 100.0).clamp(0.0, 1.0);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(status_color),
                )
                .child(
                    div()
                        .w(px(86.0))
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .truncate()
                        .child(SharedString::from(quota.provider.clone())),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(SharedString::from(quota.window_label.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(80.0))
                        .h(px(6.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(bt.surface_raised)
                        .child(
                            div()
                                .h_full()
                                .w(relative(fill_frac))
                                .rounded_full()
                                .bg(status_color),
                        ),
                )
                .child(
                    div()
                        .w(px(62.0))
                        .flex_shrink_0()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.5))
                        .text_color(bt.text)
                        .flex()
                        .justify_end()
                        .child(SharedString::from(format!("{}% left", quota.remaining_pct))),
                )
                .child(
                    div()
                        .w(px(74.0))
                        .flex_shrink_0()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .flex()
                        .justify_end()
                        .child(SharedString::from(quota.resets_in.clone())),
                ),
        )
        .when_some(quota.banked_note.as_ref(), |el, note| {
            el.child(
                div()
                    .pl(px(17.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(bt.success.opacity(0.12))
                            .text_size(px(10.5))
                            .text_color(bt.success_muted)
                            .child(SharedString::from(note.clone())),
                    ),
            )
        })
        .into_any_element()
}

fn render_activity_heatmap_section(report: &UsageAnalyticsReport, bt: &BezelTheme) -> AnyElement {
    let mut normalized_weeks: Vec<[u8; 7]> = Vec::with_capacity(HEATMAP_WEEKS);
    if report.heatmap_weeks.len() >= HEATMAP_WEEKS {
        let start = report.heatmap_weeks.len() - HEATMAP_WEEKS;
        normalized_weeks.extend_from_slice(&report.heatmap_weeks[start..]);
    } else {
        let pad = HEATMAP_WEEKS - report.heatmap_weeks.len();
        normalized_weeks.extend(std::iter::repeat_n([0u8; 7], pad));
        normalized_weeks.extend_from_slice(&report.heatmap_weeks);
    }

    let month_labels = rolling_heatmap_month_labels(current_calendar_month_index());
    let month_headers: Vec<AnyElement> = month_labels
        .iter()
        .map(|&month| {
            div()
                .text_size(px(10.0))
                .text_color(bt.text_faint)
                .child(month)
                .into_any_element()
        })
        .collect();

    let weekday_labels: Vec<AnyElement> = (0..7)
        .map(|row| {
            let label = match row {
                1 => "M",
                3 => "W",
                5 => "F",
                _ => "",
            };
            div()
                .h(px(9.0))
                .flex()
                .items_center()
                .text_size(px(9.0))
                .text_color(bt.text_faint)
                .child(label)
                .into_any_element()
        })
        .collect();

    let columns: Vec<AnyElement> = normalized_weeks
        .iter()
        .map(|week| {
            let cells: Vec<AnyElement> = week
                .iter()
                .map(|&lvl| {
                    div()
                        .w(px(9.0))
                        .h(px(9.0))
                        .rounded(px(2.0))
                        .bg(heatmap_cell_color(lvl, bt))
                        .into_any_element()
                })
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_shrink_0()
                .children(cells)
                .into_any_element()
        })
        .collect();

    let legend_cells: Vec<AnyElement> = (0..=4u8)
        .map(|lvl| {
            div()
                .w(px(9.0))
                .h(px(9.0))
                .rounded(px(2.0))
                .bg(heatmap_cell_color(lvl, bt))
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child("Activity"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .child("Past 52 weeks"),
                ),
        )
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(7.0))
                // Month headers
                .child(
                    div()
                        .w_full()
                        .pl(px(18.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .children(month_headers),
                )
                // Weekday labels + 52x7 grid
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w(px(13.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(weekday_labels),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .gap(px(2.0))
                                .overflow_hidden()
                                .children(columns),
                        ),
                )
                // Footer summary + Less/More legend
                .child(
                    div()
                        .w_full()
                        .pt(px(3.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(SharedString::from(format!(
                                    "{} active days · longest streak {} days",
                                    report.active_days, report.longest_streak
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child("Less"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .children(legend_cells),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child("More"),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn render_usage_details_tab(report: &UsageAnalyticsReport, bt: &BezelTheme) -> AnyElement {
    let summary_rows: [(&str, String); 6] = [
        (
            "Tightest Quota",
            format!("{}% left ({})", report.tightest_quota_pct, report.tightest_provider),
        ),
        (
            "Past Year Total",
            format!(
                "{} · {} requests",
                format_usd_whole(report.past_year_cost_usd),
                report.past_year_requests
            ),
        ),
        (
            "Last 30 Days",
            format!(
                "{} · {} requests",
                format_usd_whole(report.last_30d_cost_usd),
                report.last_30d_requests
            ),
        ),
        (
            "Busiest Day",
            format!(
                "{} · {} ({} requests)",
                report.busiest_day_label,
                format_usd_whole(report.busiest_day_cost_usd),
                report.busiest_day_requests
            ),
        ),
        ("Active Days (52w)", format!("{} days", report.active_days)),
        (
            "Longest Streak",
            format!("{} consecutive days", report.longest_streak),
        ),
    ];

    let summary_items: Vec<AnyElement> = summary_rows
        .into_iter()
        .map(|(label, val)| {
            div()
                .w_full()
                .py(px(6.0))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(div().text_size(px(12.0)).text_color(bt.text_muted).child(label))
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(12.0))
                        .text_color(bt.text)
                        .child(SharedString::from(val)),
                )
                .into_any_element()
        })
        .collect();

    let quota_table_rows: Vec<AnyElement> = if report.quotas.is_empty() {
        vec![
            div()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child("No provider quotas available.")
                .into_any_element(),
        ]
    } else {
        report
            .quotas
            .iter()
            .map(|q| {
                let note = q.banked_note.as_deref().unwrap_or("—");
                div()
                    .w_full()
                    .py(px(6.5))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .truncate()
                            .child(SharedString::from(q.provider.clone())),
                    )
                    .child(
                        div()
                            .w(px(86.0))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(SharedString::from(q.window_label.clone())),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .flex_shrink_0()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(quota_status_color(q.remaining_pct, bt))
                            .child(SharedString::from(format!("{}% left", q.remaining_pct))),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_shrink_0()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(bt.text_faint)
                            .child(SharedString::from(q.resets_in.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.0))
                            .text_color(if q.banked_note.is_some() {
                                bt.success_muted
                            } else {
                                bt.text_faint
                            })
                            .truncate()
                            .child(SharedString::from(note.to_string())),
                    )
                    .into_any_element()
            })
            .collect()
    };

    let active_30d_days = report
        .daily_30d_bars
        .iter()
        .filter(|&&v| v.is_finite() && v > 0.01)
        .count();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        // Provider Quotas table
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .pb(px(4.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child("Provider Quotas"),
                )
                .child(
                    div()
                        .w_full()
                        .pb(px(4.0))
                        .border_b_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(96.0))
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("PROVIDER"),
                        )
                        .child(
                            div()
                                .w(px(86.0))
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("WINDOW"),
                        )
                        .child(
                            div()
                                .w(px(76.0))
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("REMAINING"),
                        )
                        .child(
                            div()
                                .w(px(80.0))
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("RESETS IN"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("NOTES"),
                        ),
                )
                .children(quota_table_rows),
        )
        // 30-day breakdown strip
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child("30-Day Daily Volume"),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(SharedString::from(format!(
                                    "{active_30d_days}/30 active days · {} · {} req",
                                    format_usd_whole(report.last_30d_cost_usd),
                                    report.last_30d_requests
                                ))),
                        ),
                )
                .child(render_30d_sparkline(&report.daily_30d_bars, 36.0, bt)),
        )
        // Aggregate metrics table
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(bt.surface)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .pb(px(4.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .child("Analytics Summary"),
                )
                .children(summary_items),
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
    fn format_compact_tokens_covers_small_k_and_m_ranges() {
        assert_eq!(format_compact_tokens(0), "0");
        assert_eq!(format_compact_tokens(420), "420");
        assert_eq!(format_compact_tokens(999), "999");
        assert_eq!(format_compact_tokens(1_000), "1K");
        assert_eq!(format_compact_tokens(8_600), "8.6K");
        assert_eq!(format_compact_tokens(53_000), "53K");
        assert_eq!(format_compact_tokens(122_400), "122K");
        assert_eq!(format_compact_tokens(200_000), "200K");
        assert_eq!(format_compact_tokens(999_950), "1M");
        assert_eq!(format_compact_tokens(1_000_000), "1M");
        assert_eq!(format_compact_tokens(1_250_000), "1.2M");
    }

    #[test]
    fn filter_catalog_models_supports_provider_role_prefix_and_substrings() {
        let all = filter_catalog_models("", None);
        assert_eq!(all.len(), PI_MODEL_CATALOG.len());

        let anthropic_only = filter_catalog_models("", Some("anthropic"));
        assert!(!anthropic_only.is_empty());
        assert!(anthropic_only.iter().all(|m| m.provider == "anthropic"));

        let smol_models = filter_catalog_models("@smol", None);
        assert!(!smol_models.is_empty());
        assert!(smol_models.iter().all(|m| m.roles.contains(&"smol")));

        let plan_models = filter_catalog_models("@plan", None);
        assert!(!plan_models.is_empty());
        assert!(plan_models.iter().all(|m| m.roles.contains(&"plan")));

        let claude_plan = filter_catalog_models("claude @plan", None);
        assert_eq!(claude_plan.len(), 1);
        assert_eq!(claude_plan[0].id, "claude-opus-4-6");

        let bare_at = filter_catalog_models("@", None);
        assert_eq!(bare_at.len(), PI_MODEL_CATALOG.len());

        let by_display = filter_catalog_models("Gemini 2.5", None);
        assert_eq!(by_display.len(), 2);

        let none_found = filter_catalog_models("@nonexistent_role_xyz", None);
        assert!(none_found.is_empty());
    }

    #[test]
    fn heatmap_cell_color_escalates_alpha_across_levels() {
        let dark = BezelTheme::dark();
        let c0 = heatmap_cell_color(0, &dark);
        let c1 = heatmap_cell_color(1, &dark);
        let c2 = heatmap_cell_color(2, &dark);
        let c3 = heatmap_cell_color(3, &dark);
        let c4 = heatmap_cell_color(4, &dark);
        let c9 = heatmap_cell_color(9, &dark);

        assert_ne!(c0, c1);
        assert!(c1.a < c2.a);
        assert!(c2.a < c3.a);
        assert!(c3.a < c4.a);
        assert!((c1.a - 0.28).abs() < 0.01);
        assert!((c2.a - 0.50).abs() < 0.01);
        assert!((c3.a - 0.74).abs() < 0.01);
        assert!((c4.a - 1.0).abs() < 0.01);
        assert_eq!(c4, c9);

        // When theme has a chromatic accent, heatmap respects that accent hue.
        let mut tinted = BezelTheme::dark();
        tinted.accent = rgb(0x9333ea).into();
        let t1 = heatmap_cell_color(1, &tinted);
        let t4 = heatmap_cell_color(4, &tinted);
        assert!((t1.h - tinted.accent.h).abs() < 0.01);
        assert!((t4.a - 1.0).abs() < 0.01);
    }

    #[test]
    fn context_slice_color_maps_all_runtime_and_tern_roles() {
        let bt = BezelTheme::dark();
        let roles = [
            "accent", "purple", "indigo", "cyan", "blue", "violet", "emerald", "teal", "amber",
            "orange", "rose", "pink", "warning", "buffer", "gray", "slate", "muted", "free",
        ];
        for role in roles {
            let color = context_slice_color(role, &bt);
            assert!(color.a > 0.0, "expected visible alpha for role {role}");
        }
    }

    #[test]
    fn thinking_slider_ratio_maps_cleanly_across_supported_levels() {
        let all = PiThinkingLevel::ALL;
        assert_eq!(thinking_level_for_slider_ratio(all, 0.0), PiThinkingLevel::Off);
        assert_eq!(thinking_level_for_slider_ratio(all, -0.5), PiThinkingLevel::Off);
        assert_eq!(thinking_level_for_slider_ratio(all, 0.5), PiThinkingLevel::Medium);
        assert_eq!(thinking_level_for_slider_ratio(all, 1.0), PiThinkingLevel::Max);
        assert_eq!(thinking_level_for_slider_ratio(all, 1.5), PiThinkingLevel::Max);
        assert_eq!(thinking_level_for_slider_ratio(all, f32::NAN), PiThinkingLevel::Off);

        let subset = &[PiThinkingLevel::Off, PiThinkingLevel::Low, PiThinkingLevel::High];
        assert_eq!(thinking_level_for_slider_ratio(subset, 0.0), PiThinkingLevel::Off);
        assert_eq!(thinking_level_for_slider_ratio(subset, 0.5), PiThinkingLevel::Low);
        assert_eq!(thinking_level_for_slider_ratio(subset, 1.0), PiThinkingLevel::High);

        // Notch dot ratios must align dead-center with thumb snap positions and round-trip cleanly.
        assert_eq!(thinking_slider_notch_ratio(0, 0), 0.0);
        assert_eq!(thinking_slider_notch_ratio(0, 1), 0.0);
        for (idx, &expected) in all.iter().enumerate() {
            let ratio = thinking_slider_notch_ratio(idx, all.len());
            assert_eq!(thinking_level_for_slider_ratio(all, ratio), expected);
        }
        assert!((thinking_slider_notch_ratio(1, 3) - 0.5).abs() < 1e-6);
        assert!((thinking_slider_notch_ratio(3, 7) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rolling_heatmap_month_labels_ends_on_current_calendar_month() {
        // December (11) -> Jan..Dec
        assert_eq!(
            rolling_heatmap_month_labels(11),
            ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
        );
        // January (0) -> Feb..Jan
        assert_eq!(
            rolling_heatmap_month_labels(0),
            ["Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan"]
        );
        // April (3) -> May..Apr
        assert_eq!(
            rolling_heatmap_month_labels(3),
            ["May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan", "Feb", "Mar", "Apr"]
        );

        // 1970-01-01 -> Jan (0)
        assert_eq!(civil_month_from_unix_secs(0), 0);
        // 2026-04-01T00:00:00Z -> Apr (3)
        assert_eq!(civil_month_from_unix_secs(1_775_001_600), 3);
        // 2026-12-07T00:00:00Z -> Dec (11)
        assert_eq!(civil_month_from_unix_secs(1_796_601_600), 11);
    }

    #[test]
    fn filter_providers_matches_id_display_name_and_auth_source() {
        let providers = vec![
            PiProviderSummary {
                id: "anthropic".to_string(),
                display_name: "Anthropic".to_string(),
                model_count: 3,
                authenticated: true,
                auth_source: "Connected".to_string(),
                is_active: true,
                default_model: Some("claude-sonnet-4-6".to_string()),
            },
            PiProviderSummary {
                id: "openai-codex".to_string(),
                display_name: "OpenAI Codex".to_string(),
                model_count: 2,
                authenticated: true,
                auth_source: "OAuth".to_string(),
                is_active: false,
                default_model: Some("gpt-5.4".to_string()),
            },
        ];

        assert_eq!(filter_providers(&providers, "").len(), 2);
        assert_eq!(filter_providers(&providers, "codex").len(), 1);
        assert_eq!(filter_providers(&providers, "codex")[0].id, "openai-codex");
        assert_eq!(filter_providers(&providers, "oauth")[0].id, "openai-codex");
        assert_eq!(filter_providers(&providers, "ANTHROPIC")[0].id, "anthropic");
        assert!(filter_providers(&providers, "nonexistent").is_empty());
    }

    #[test]
    fn provider_rail_and_available_model_filtering_work_together() {
        let models = vec![
            PiAvailableModel {
                id: "gpt-5.4".to_string(),
                display_name: "GPT-5.4".to_string(),
                provider: "openai-codex".to_string(),
                context_window: 272_000,
                roles: vec!["default".to_string(), "task".to_string()],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: Some(57),
                reasoning: true,
            },
            PiAvailableModel {
                id: "claude-opus-4-6".to_string(),
                display_name: "Claude Opus 4.6".to_string(),
                provider: "anthropic".to_string(),
                context_window: 1_000_000,
                roles: vec!["plan".to_string(), "advisor".to_string()],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: Some(59),
                reasoning: true,
            },
            PiAvailableModel {
                id: "claude-sonnet-4-6".to_string(),
                display_name: "Claude Sonnet 4.6".to_string(),
                provider: "Anthropic".to_string(),
                context_window: 200_000,
                roles: vec!["default".to_string(), "subagent".to_string()],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: Some(62),
                reasoning: true,
            },
        ];

        // Deduplicates providers case-insensitively with leading `None` (All)
        let rail = collect_provider_rail_entries(&models);
        assert_eq!(
            rail,
            vec![
                None,
                Some("openai-codex".to_string()),
                Some("anthropic".to_string()),
            ]
        );

        // Provider filter narrows list case-insensitively
        let anthropic = filter_available_models(&models, "", Some("anthropic"));
        assert_eq!(anthropic.len(), 2);

        // Provider filter + @role query composes cleanly
        let anthropic_plan = filter_available_models(&models, "@plan", Some("anthropic"));
        assert_eq!(anthropic_plan.len(), 1);
        assert_eq!(anthropic_plan[0].id, "claude-opus-4-6");

        let codex_default = filter_available_models(&models, "@default", Some("openai-codex"));
        assert_eq!(codex_default.len(), 1);
        assert_eq!(codex_default[0].id, "gpt-5.4");

        // Role badge dots cover primary Tern roles and leave secondary pills dotless
        assert!(role_badge_dot_color("default").is_some());
        assert!(role_badge_dot_color("task").is_some());
        assert!(role_badge_dot_color("subagent").is_some());
        assert!(role_badge_dot_color("vision").is_some());
        assert!(role_badge_dot_color("plan").is_none());
    }

    #[test]
    fn collect_provider_rail_entries_skips_blank_providers() {
        let models = vec![
            PiAvailableModel {
                id: "orphan-empty".to_string(),
                display_name: "Orphan Empty".to_string(),
                provider: "".to_string(),
                context_window: 128_000,
                roles: vec![],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: None,
                reasoning: false,
            },
            PiAvailableModel {
                id: "orphan-ws".to_string(),
                display_name: "Orphan WS".to_string(),
                provider: "   \t  ".to_string(),
                context_window: 128_000,
                roles: vec![],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: None,
                reasoning: false,
            },
            PiAvailableModel {
                id: "gpt-5.4".to_string(),
                display_name: "GPT-5.4".to_string(),
                provider: " openai-codex ".to_string(),
                context_window: 400_000,
                roles: vec!["default".to_string()],
                supported_thinking_levels: PiThinkingLevel::ALL.to_vec(),
                speed_score: Some(80),
                reasoning: true,
            },
        ];

        assert_eq!(
            collect_provider_rail_entries(&models),
            vec![None, Some("openai-codex".to_string())]
        );
    }
}
