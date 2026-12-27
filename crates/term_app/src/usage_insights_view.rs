use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, popover_shadows, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Corners, Edges, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent,
    ParentElement, PathBuilder, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Task, Window, canvas, div, point, quad, size, BorderStyle,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use term_core::{
    DailyUsageBucket, LayoutMode, ModelUsageSummary, OmpUsageDataset, OmpUsageRange,
    OmpUsageReport, ProjectUsageSummary, TokenKind, build_usage_report, format_compact_tokens,
    format_usd, load_omp_usage_dataset, nice_cost_axis_ceiling, nice_token_axis_ceiling,
};

/// Events emitted by `UsageInsightsView` to `ShellView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageInsightsEvent {
    Close,
    OpenOmpAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SpendBarMode {
    #[default]
    SharePct,
    AbsoluteUsd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BreakdownTab {
    #[default]
    Models,
    Projects,
}

const CHART_LEFT_GUTTER: f32 = 46.0;
const CHART_RIGHT_PAD: f32 = 14.0;
const CHART_TOP_PAD: f32 = 10.0;
const CHART_BOTTOM_GUTTER: f32 = 34.0;

/// Retained entity view for the OMP Usage Insights dashboard.
pub struct UsageInsightsView {
    focus_handle: FocusHandle,
    dataset: Option<OmpUsageDataset>,
    report: Option<OmpUsageReport>,
    loading: bool,
    load_revision: u64,
    load_task: Option<Task<()>>,
    range: OmpUsageRange,
    user_picked_range: bool,
    project_filter: Option<String>,
    project_menu_open: bool,
    hidden_token_kinds: HashSet<TokenKind>,
    spend_bar_mode: SpendBarMode,
    breakdown_tab: BreakdownTab,
    area_hovered_day: Option<usize>,
    bar_hovered_day: Option<usize>,
    area_bounds: Rc<Cell<Bounds<Pixels>>>,
    bar_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl EventEmitter<UsageInsightsEvent> for UsageInsightsView {}

impl Focusable for UsageInsightsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl UsageInsightsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            dataset: None,
            report: None,
            loading: false,
            load_revision: 0,
            load_task: None,
            range: OmpUsageRange::Last30Days,
            user_picked_range: false,
            project_filter: None,
            project_menu_open: false,
            hidden_token_kinds: HashSet::new(),
            spend_bar_mode: SpendBarMode::SharePct,
            breakdown_tab: BreakdownTab::Models,
            area_hovered_day: None,
            bar_hovered_day: None,
            area_bounds: Rc::new(Cell::new(Bounds::default())),
            bar_bounds: Rc::new(Cell::new(Bounds::default())),
        };
        view.refresh_async(cx);
        view
    }

    pub fn refresh_async(&mut self, cx: &mut Context<Self>) {
        self.load_revision = self.load_revision.wrapping_add(1);
        let rev = self.load_revision;
        self.loading = true;
        cx.notify();

        let bg = cx.background_executor().clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let dataset = bg.spawn(async move { load_omp_usage_dataset() }).await;
            let _ = this.update(cx, |view, cx| {
                if view.load_revision != rev {
                    return;
                }
                view.loading = false;
                // Keep project filter only if it still exists in the refreshed dataset.
                if let Some(pf) = &view.project_filter
                    && !dataset.projects.iter().any(|(k, _)| k == pf)
                {
                    view.project_filter = None;
                }
                let mut report =
                    build_usage_report(&dataset, view.range, view.project_filter.as_deref());
                // If the default 30-day window is empty but older sessions exist, show All Time
                // automatically on first load so the user immediately sees their real data.
                if !view.user_picked_range
                    && report.totals.requests == 0
                    && !dataset.events.is_empty()
                    && view.range != OmpUsageRange::AllTime
                {
                    view.range = OmpUsageRange::AllTime;
                    report =
                        build_usage_report(&dataset, view.range, view.project_filter.as_deref());
                }
                view.dataset = Some(dataset);
                view.report = Some(report);
                view.area_hovered_day = None;
                view.bar_hovered_day = None;
                cx.notify();
            });
        }));
    }

    fn rebuild_report(&mut self, cx: &mut Context<Self>) {
        if let Some(dataset) = &self.dataset {
            self.report = Some(build_usage_report(
                dataset,
                self.range,
                self.project_filter.as_deref(),
            ));
            self.area_hovered_day = None;
            self.bar_hovered_day = None;
        }
        cx.notify();
    }

    fn set_range(&mut self, range: OmpUsageRange, cx: &mut Context<Self>) {
        self.user_picked_range = true;
        if self.range == range {
            return;
        }
        self.range = range;
        self.rebuild_report(cx);
    }

    fn set_project_filter(&mut self, project_key: Option<String>, cx: &mut Context<Self>) {
        self.project_menu_open = false;
        if self.project_filter == project_key {
            return;
        }
        self.project_filter = project_key;
        self.rebuild_report(cx);
    }

    fn toggle_token_kind(&mut self, kind: TokenKind, cx: &mut Context<Self>) {
        if self.hidden_token_kinds.contains(&kind) {
            self.hidden_token_kinds.remove(&kind);
        } else if self.hidden_token_kinds.len() + 1 < TokenKind::STACK_ORDER.len() {
            // Keep at least one series visible.
            self.hidden_token_kinds.insert(kind);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.key == "escape" && !ks.modifiers.platform && !ks.modifiers.control {
            if self.project_menu_open {
                self.project_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            } else {
                cx.emit(UsageInsightsEvent::Close);
                cx.stop_propagation();
            }
        } else if ks.key == "r" && ks.modifiers.platform && !ks.modifiers.shift {
            self.refresh_async(cx);
            cx.stop_propagation();
        }
    }

    fn token_kind_color(kind: TokenKind, is_dark: bool) -> Hsla {
        match (kind, is_dark) {
            (TokenKind::CacheRead, true) => rgb_hex(0x8B7CF6),
            (TokenKind::CacheRead, false) => rgb_hex(0x6D5CE7),
            (TokenKind::Input, true) => rgb_hex(0x22B573),
            (TokenKind::Input, false) => rgb_hex(0x13945A),
            (TokenKind::CacheWrite, true) => rgb_hex(0xDE9614),
            (TokenKind::CacheWrite, false) => rgb_hex(0xBE7A06),
            (TokenKind::Output, true) => rgb_hex(0xEB578D),
            (TokenKind::Output, false) => rgb_hex(0xCE3670),
        }
    }

    fn model_series_color(slot: usize, is_dark: bool) -> Hsla {
        const DARK_PALETTE: [u32; 6] = [
            0x7BA4D0, // Steel blue (primary model, matching Volt)
            0xE77C6C, // Warm coral
            0x39B97A, // Emerald green
            0xC495C6, // Soft lavender
            0xE3A942, // Warm amber
            0x62B8C7, // Cool cyan
        ];
        const LIGHT_PALETTE: [u32; 6] = [
            0x4A7DB3,
            0xD45A4A,
            0x1E965B,
            0x9B6AA0,
            0xC48418,
            0x2E8F9F,
        ];
        let hex = if is_dark {
            DARK_PALETTE[slot % DARK_PALETTE.len()]
        } else {
            LIGHT_PALETTE[slot % LIGHT_PALETTE.len()]
        };
        rgb_hex(hex)
    }

    fn card_surface(tokens: &ThemeTokens) -> Hsla {
        if tokens.is_dark {
            mix_hsla(tokens.pane_bg, Hsla::white(), 0.032)
        } else {
            mix_hsla(tokens.pane_bg, Hsla::black(), 0.022)
        }
    }

    fn render_header(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = tokens.is_dark;
        let active_project_label: SharedString = match (&self.project_filter, &self.dataset) {
            (Some(key), Some(ds)) => ds
                .projects
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, l)| SharedString::from(l.clone()))
                .unwrap_or_else(|| SharedString::from(key.clone())),
            _ => SharedString::from("All projects"),
        };

        let meta_subtitle: SharedString = if self.loading && self.dataset.is_none() {
            "Scanning OMP sessions…".into()
        } else if let Some(ds) = &self.dataset {
            if ds.scanned_files == 0 {
                format!("OMP sessions · {}", ds.sessions_dir.display()).into()
            } else {
                format!(
                    "{} OMP session files · refreshed in {}ms",
                    ds.scanned_files, ds.scan_ms
                )
                .into()
            }
        } else {
            "OMP session analytics".into()
        };

        let seg_bg = if is_dark {
            Hsla::white().opacity(0.05)
        } else {
            Hsla::black().opacity(0.045)
        };
        let seg_active_bg = if is_dark {
            Hsla::white().opacity(0.12)
        } else {
            Hsla::white().opacity(0.92)
        };

        let _ = seg_active_bg;
        let range_control = div()
            .p(px(2.5))
            .rounded(px(8.0))
            .bg(seg_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(OmpUsageRange::ALL.iter().copied().map(|r| {
                let active = self.range == r;
                let btn = Button::new(SharedString::from(format!("usage-range-{}", r.label())))
                    .xsmall()
                    .label(r.label())
                    .tooltip(r.description())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_range(r, cx);
                    }));
                if active { btn.outline() } else { btn.ghost() }
            }));

        let has_projects = self
            .dataset
            .as_ref()
            .is_some_and(|ds| !ds.projects.is_empty());

        let project_btn = has_projects.then(|| {
            let open = self.project_menu_open;
            let filtered = self.project_filter.is_some();
            let hover_bg = tokens.hover_bg;
            div()
                .relative()
                .child(
                    div()
                        .id("usage-project-filter-btn")
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(if open || filtered {
                            tokens.active_bg
                        } else {
                            seg_bg
                        })
                        .border_1()
                        .border_color(if open || filtered {
                            tokens.border_strong
                        } else {
                            tokens.border_subtle
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Icon::new(IconName::Folder)
                                .size(px(12.5))
                                .text_color(if filtered {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(
                            div()
                                .max_w(px(140.0))
                                .truncate()
                                .font_family(tokens.ui_sans.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(active_project_label.clone()),
                        )
                        .child(
                            Icon::new(if open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_muted),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.project_menu_open = !this.project_menu_open;
                            cx.notify();
                        })),
                )
                .when(open, |d| {
                    d.child(self.render_project_popover(tokens, cx))
                })
        });

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .flex_wrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(px(8.0))
                            .bg(tokens.accent.opacity(if is_dark { 0.14 } else { 0.11 }))
                            .border_1()
                            .border_color(tokens.accent.opacity(0.28))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::ChartSpline)
                                    .size(px(15.0))
                                    .text_color(tokens.accent),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.5))
                            .child(
                                div()
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Usage Insights"),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(meta_subtitle),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(project_btn, |d, el| d.child(el))
                    .child(range_control)
                    .child(
                        Button::new("usage-refresh-btn")
                            .ghost()
                            .small()
                            .icon(IconName::RefreshCw)
                            .tooltip("Refresh OMP sessions (⌘R)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_async(cx);
                            })),
                    )
                    .child(
                        Button::new("usage-close-btn")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .tooltip("Close Usage Insights (Esc)")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(UsageInsightsEvent::Close);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_project_popover(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let projects = self
            .dataset
            .as_ref()
            .map(|d| d.projects.clone())
            .unwrap_or_default();
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let all_selected = self.project_filter.is_none();

        div()
            .id("usage-project-popover")
            .occlude()
            .absolute()
            .top(px(34.0))
            .right_0()
            .w(px(230.0))
            .max_h(px(260.0))
            .overflow_y_scrollbar()
            .p(px(5.0))
            .rounded(px(10.0))
            .bg(tokens.surface_dialog)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(tokens.is_dark))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("usage-proj-all")
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .when(all_selected, |d| d.bg(active_bg))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(12.0))
                            .font_weight(if all_selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(tokens.text)
                            .child("All projects"),
                    )
                    .when(all_selected, |d| {
                        d.child(
                            Icon::new(IconName::Check)
                                .size(px(12.0))
                                .text_color(tokens.accent),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_project_filter(None, cx);
                    })),
            )
            .children(projects.into_iter().map(|(key, label)| {
                let selected = self.project_filter.as_deref() == Some(key.as_str());
                let key_for_click = key.clone();
                div()
                    .id(SharedString::from(format!("usage-proj-opt-{key}")))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .when(selected, |d| d.bg(active_bg))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(12.0))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(tokens.text)
                            .child(label),
                    )
                    .when(selected, |d| {
                        d.child(
                            Icon::new(IconName::Check)
                                .size(px(12.0))
                                .text_color(tokens.accent),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_project_filter(Some(key_for_click.clone()), cx);
                    }))
            }))
            .into_any_element()
    }

    fn render_kpi_strip(&self, report: &OmpUsageReport, tokens: &ThemeTokens) -> AnyElement {
        let totals = &report.totals;
        let avg_daily_cost = if totals.active_days > 0 {
            totals.total_cost / totals.active_days as f64
        } else {
            0.0
        };
        let spend_sub = if totals.active_days > 0 {
            format!("{}/active day", format_usd(avg_daily_cost))
        } else {
            report.range.description().to_string()
        };
        let tok_sub = format!(
            "{} {}",
            totals.requests,
            if totals.requests == 1 {
                "request"
            } else {
                "requests"
            }
        );
        let cache_sub = format!("{} cached", format_compact_tokens(totals.cache_read_tokens));
        let sess_sub = format!(
            "{} active {}",
            totals.active_days,
            if totals.active_days == 1 {
                "day"
            } else {
                "days"
            }
        );

        let kpi_card = |id: &'static str,
                        label: &'static str,
                        value: String,
                        sub: String,
                        accent_opt: Option<Hsla>| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(150.0))
                .px(px(15.0))
                .py(px(12.0))
                .rounded(px(11.0))
                .bg(Self::card_surface(tokens))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent_opt.unwrap_or(tokens.text))
                        .child(value),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint)
                        .child(sub),
                )
        };

        div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(10.0))
            .child(kpi_card(
                "kpi-spend",
                "Total spend",
                format_usd(totals.total_cost),
                spend_sub,
                None,
            ))
            .child(kpi_card(
                "kpi-tokens",
                "Total tokens",
                format_compact_tokens(totals.total_tokens),
                tok_sub,
                None,
            ))
            .child(kpi_card(
                "kpi-cache",
                "Cache hit rate",
                format!("{:.1}%", totals.cache_hit_pct),
                cache_sub,
                Some(Self::token_kind_color(TokenKind::CacheRead, tokens.is_dark)),
            ))
            .child(kpi_card(
                "kpi-sessions",
                "Sessions",
                totals.session_count.to_string(),
                sess_sub,
                None,
            ))
            .into_any_element()
    }

    // ── Card 1: Volt-style Stacked Area Chart (Tokens per day by kind) ────────

    fn render_token_area_card(
        &self,
        report: &OmpUsageReport,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let visible_kinds: Vec<TokenKind> = TokenKind::STACK_ORDER
            .iter()
            .copied()
            .filter(|k| !self.hidden_token_kinds.contains(k))
            .collect();

        let max_visible = report
            .days
            .iter()
            .map(|d| {
                visible_kinds
                    .iter()
                    .map(|&k| d.tokens_for_kind(k))
                    .sum::<u64>()
            })
            .max()
            .unwrap_or(0);
        let y_ceil = nice_token_axis_ceiling(max_visible);
        let y_ticks = [y_ceil, y_ceil / 2, 0];

        let legend = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.0))
            .children(TokenKind::STACK_ORDER.iter().copied().map(|kind| {
                let hidden = self.hidden_token_kinds.contains(&kind);
                let color = Self::token_kind_color(kind, is_dark);
                let hover_bg = tokens.hover_bg;
                div()
                    .id(SharedString::from(format!("tok-legend-{kind:?}")))
                    .px(px(5.0))
                    .py(px(2.5))
                    .ml(px(-5.0))
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(6.5))
                    .when(hidden, |d| d.opacity(0.42))
                    .child(
                        div()
                            .w(px(10.0))
                            .h(px(10.0))
                            .rounded(px(2.5))
                            .bg(color),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(12.5))
                            .text_color(if hidden {
                                tokens.text_faint
                            } else {
                                tokens.text_muted
                            })
                            .child(kind.label()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_token_kind(kind, cx);
                    }))
            }));

        // Build per-series stacked top values (bottom -> top) for the canvas painter.
        let n_days = report.days.len();
        let mut cumulative: Vec<f32> = vec![0.0; n_days];
        let mut bands: Vec<(TokenKind, Hsla, Vec<f32>, Vec<f32>)> = Vec::new();
        for &kind in &visible_kinds {
            let lower = cumulative.clone();
            for (i, d) in report.days.iter().enumerate() {
                cumulative[i] += d.tokens_for_kind(kind) as f32;
            }
            let upper = cumulative.clone();
            bands.push((
                kind,
                Self::token_kind_color(kind, is_dark),
                lower,
                upper,
            ));
        }

        let hovered_ix = self.area_hovered_day.filter(|&i| i < n_days);
        let bounds_writer = Rc::clone(&self.area_bounds);
        let bounds_for_move = Rc::clone(&self.area_bounds);

        let grid_color = if is_dark {
            Hsla::white().opacity(0.12)
        } else {
            Hsla::black().opacity(0.11)
        };
        let crosshair_color = if is_dark {
            Hsla::white().opacity(0.24)
        } else {
            Hsla::black().opacity(0.22)
        };
        let dot_ring = Self::token_kind_color(TokenKind::Output, is_dark);
        let dot_core = Self::card_surface(tokens);
        let y_ceil_f = y_ceil.max(1) as f32;

        let chart_h = 228.0_f32;
        let chart_canvas = canvas(
            move |bounds, _window, _cx| {
                bounds_writer.set(bounds);
            },
            move |bounds: Bounds<Pixels>, (), window, _cx| {
                let bx: f32 = bounds.origin.x.into();
                let by: f32 = bounds.origin.y.into();
                let bw: f32 = bounds.size.width.into();
                let bh: f32 = bounds.size.height.into();
                let plot_l = bx + CHART_LEFT_GUTTER;
                let plot_r = (bx + bw - CHART_RIGHT_PAD).max(plot_l + 20.0);
                let plot_t = by + CHART_TOP_PAD;
                let plot_b = (by + bh - CHART_BOTTOM_GUTTER).max(plot_t + 20.0);
                let plot_w = plot_r - plot_l;
                let plot_h = plot_b - plot_t;

                // Horizontal dotted grid lines (0, mid, max).
                for step in 0..=2 {
                    let frac = step as f32 / 2.0;
                    let gy = plot_b - frac * plot_h;
                    paint_dotted_hline(window, plot_l, plot_r, gy, grid_color);
                }

                if n_days == 0 {
                    return;
                }

                let xs: Vec<f32> = (0..n_days)
                    .map(|i| day_index_to_x(i, n_days, plot_l, plot_w))
                    .collect();

                // Paint each stacked band: subtle fill + 45° diagonal hatch + smooth top stroke.
                for (band_ix, (_kind, color, lower_vals, upper_vals)) in bands.iter().enumerate() {
                    let upper_pts: Vec<(f32, f32)> = xs
                        .iter()
                        .zip(upper_vals.iter())
                        .map(|(&x, &v)| (x, plot_b - (v / y_ceil_f).clamp(0.0, 1.0) * plot_h))
                        .collect();
                    let lower_pts: Vec<(f32, f32)> = xs
                        .iter()
                        .zip(lower_vals.iter())
                        .map(|(&x, &v)| (x, plot_b - (v / y_ceil_f).clamp(0.0, 1.0) * plot_h))
                        .collect();

                    let upper_dense = sample_monotone_polyline(&upper_pts, 10, plot_t, plot_b);
                    let lower_dense = sample_monotone_polyline(&lower_pts, 10, plot_t, plot_b);

                    // Area polygon fill
                    if upper_dense.len() >= 2 {
                        let mut fill_pb = PathBuilder::fill();
                        fill_pb.move_to(point(px(upper_dense[0].0), px(upper_dense[0].1)));
                        for &(x, y) in upper_dense.iter().skip(1) {
                            fill_pb.line_to(point(px(x), px(y)));
                        }
                        for &(x, y) in lower_dense.iter().rev() {
                            fill_pb.line_to(point(px(x), px(y)));
                        }
                        fill_pb.close();
                        if let Ok(path) = fill_pb.build() {
                            window.paint_path(
                                path,
                                color.opacity(if is_dark { 0.14 } else { 0.12 }),
                            );
                        }

                        // Diagonal 45° hatch lines clipped precisely between lower & upper curves
                        paint_diagonal_hatch_between_curves(
                            window,
                            plot_l,
                            plot_r,
                            plot_t,
                            plot_b,
                            &upper_dense,
                            &lower_dense,
                            7.0,
                            color.opacity(if is_dark { 0.30 } else { 0.24 }),
                        );

                        // Smooth top curve stroke: the bottommost visible band strokes the full
                        // baseline (including flat zero days), while stacked upper bands only
                        // stroke segments where that band has positive thickness so flat zero
                        // days stay clean lavender instead of overdrawn pink.
                        if band_ix == 0 {
                            let mut stroke_pb = PathBuilder::stroke(px(1.9));
                            stroke_pb.move_to(point(px(upper_dense[0].0), px(upper_dense[0].1)));
                            for &(x, y) in upper_dense.iter().skip(1) {
                                stroke_pb.line_to(point(px(x), px(y)));
                            }
                            if let Ok(path) = stroke_pb.build() {
                                window.paint_path(path, color.opacity(0.95));
                            }
                        } else {
                            let mut run_started = false;
                            let mut stroke_pb = PathBuilder::stroke(px(1.4));
                            let mut has_any = false;
                            for i in 0..upper_dense.len() {
                                let (ux, uy) = upper_dense[i];
                                let ly = lower_dense.get(i).map(|p| p.1).unwrap_or(plot_b);
                                let active = (ly - uy) > 0.6;
                                if active {
                                    if !run_started {
                                        stroke_pb.move_to(point(px(ux), px(uy)));
                                        run_started = true;
                                    } else {
                                        stroke_pb.line_to(point(px(ux), px(uy)));
                                        has_any = true;
                                    }
                                } else {
                                    run_started = false;
                                }
                            }
                            if has_any && let Ok(path) = stroke_pb.build() {
                                window.paint_path(path, color.opacity(0.88));
                            }
                        }
                    }
                }

                // Interactive hover crosshair + glowing anchor dot
                if let Some(ix) = hovered_ix {
                    let hx = xs[ix];
                    let top_val = cumulative[ix];
                    let hy = plot_b - (top_val / y_ceil_f).clamp(0.0, 1.0) * plot_h;

                    // Vertical crosshair
                    window.paint_quad(quad(
                        Bounds::new(point(px(hx - 0.5), px(plot_t)), size(px(1.0), px(plot_h))),
                        Corners::default(),
                        crosshair_color,
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));

                    // Outer colored dot
                    let outer_r = 5.5_f32;
                    window.paint_quad(quad(
                        Bounds::new(
                            point(px(hx - outer_r), px(hy - outer_r)),
                            size(px(outer_r * 2.0), px(outer_r * 2.0)),
                        ),
                        Corners::all(px(outer_r)),
                        dot_ring,
                        Edges::all(px(1.8)),
                        dot_core,
                        BorderStyle::Solid,
                    ));
                }
            },
        )
        .size_full();

        // Y-axis tick labels positioned in the left gutter.
        let plot_inner_h = chart_h - CHART_TOP_PAD - CHART_BOTTOM_GUTTER;
        let y_axis_labels = (0..3).map(|i| {
            let y_pos = CHART_TOP_PAD + (i as f32 / 2.0) * plot_inner_h - 7.0;
            div()
                .absolute()
                .left_0()
                .top(px(y_pos))
                .w(px(CHART_LEFT_GUTTER - 8.0))
                .flex()
                .justify_end()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(format_compact_tokens(y_ticks[i]))
        });

        // X-axis date ticks (evenly spaced, crisp, non-overlapping).
        let x_tick_indices = pick_x_tick_indices(n_days, 5);
        let measured_w: f32 = f32::from(self.area_bounds.get().size.width).max(320.0);
        let plot_w_est = (measured_w - CHART_LEFT_GUTTER - CHART_RIGHT_PAD).max(40.0);

        let x_axis_labels = x_tick_indices.into_iter().map(|ix| {
            let rel_x = day_index_to_x(ix, n_days, CHART_LEFT_GUTTER, plot_w_est);
            let clamped_left = (rel_x - 24.0).clamp(CHART_LEFT_GUTTER - 4.0, measured_w - 58.0);
            div()
                .absolute()
                .left(px(clamped_left))
                .bottom(px(5.0))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(report.days[ix].short_label.clone())
        });

        // Inverted date pill badge on the X-axis when hovering (matching Volt's `[ Oct 2 ]`).
        let hover_date_pill = hovered_ix.map(|ix| {
            let rel_x = day_index_to_x(ix, n_days, CHART_LEFT_GUTTER, plot_w_est);
            let pill_w = 56.0_f32;
            let pill_left = (rel_x - pill_w * 0.5).clamp(CHART_LEFT_GUTTER - 8.0, measured_w - pill_w - 4.0);
            let pill_bg = if is_dark {
                Hsla::white().opacity(0.94)
            } else {
                rgb_hex(0x181B22)
            };
            let pill_fg = if is_dark {
                rgb_hex(0x111318)
            } else {
                Hsla::white()
            };
            div()
                .absolute()
                .left(px(pill_left))
                .bottom(px(2.0))
                .w(px(pill_w))
                .py(px(2.5))
                .rounded_full()
                .bg(pill_bg)
                .flex()
                .items_center()
                .justify_center()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pill_fg)
                .child(report.days[ix].short_label.clone())
        });

        // Floating hover tooltip card (auto-flips left/right so it never clips).
        let hover_tooltip = hovered_ix.map(|ix| {
            let day = &report.days[ix];
            let rel_x = day_index_to_x(ix, n_days, CHART_LEFT_GUTTER, plot_w_est);
            let tip_w = 196.0_f32;
            let place_left = rel_x > CHART_LEFT_GUTTER + plot_w_est * 0.56;
            let tip_left = if place_left {
                (rel_x - tip_w - 14.0).max(CHART_LEFT_GUTTER + 4.0)
            } else {
                (rel_x + 14.0).min((measured_w - tip_w - 6.0).max(CHART_LEFT_GUTTER))
            };
            let visible_total: u64 = visible_kinds
                .iter()
                .map(|&k| day.tokens_for_kind(k))
                .sum();
            Self::render_token_tooltip(day, visible_total, tip_left, tip_w, tokens)
        });

        div()
            .w_full()
            .p(px(20.0))
            .rounded(px(12.0))
            .bg(Self::card_surface(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(report.token_headline.clone()),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(12.5))
                            .text_color(tokens.text_muted)
                            .child(report.token_subtitle.clone()),
                    ),
            )
            .child(legend)
            .child(
                div()
                    .id("usage-token-area-plot")
                    .relative()
                    .w_full()
                    .h(px(chart_h))
                    .mt(px(4.0))
                    .child(chart_canvas)
                    .children(y_axis_labels)
                    .children(x_axis_labels)
                    .when_some(hover_date_pill, |d, el| d.child(el))
                    .when_some(hover_tooltip, |d, el| d.child(el))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let b = bounds_for_move.get();
                        let bw: f32 = b.size.width.into();
                        if bw <= 1.0 || n_days == 0 {
                            return;
                        }
                        let local_x = f32::from(ev.position.x) - f32::from(b.origin.x);
                        let plot_w = (bw - CHART_LEFT_GUTTER - CHART_RIGHT_PAD).max(1.0);
                        let ix = x_to_day_index(local_x, n_days, CHART_LEFT_GUTTER, plot_w);
                        if this.area_hovered_day != ix {
                            this.area_hovered_day = ix;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.area_hovered_day.is_some() {
                            this.area_hovered_day = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_token_tooltip(
        day: &DailyUsageBucket,
        visible_total: u64,
        left_px: f32,
        width_px: f32,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let tip_bg = if is_dark {
            mix_hsla(tokens.surface_dialog, rgb_hex(0x0A0C10), 0.35)
        } else {
            tokens.surface_dialog
        };

        div()
            .absolute()
            .left(px(left_px))
            .top(px(20.0))
            .w(px(width_px))
            .px(px(13.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .bg(tip_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(tokens.ui_sans.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_muted)
                    .child(day.tooltip_label.clone()),
            )
            .children(TokenKind::TOOLTIP_ORDER.iter().copied().map(|kind| {
                let color = Self::token_kind_color(kind, is_dark);
                let val = day.tokens_for_kind(kind);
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
                                    .w(px(9.0))
                                    .h(px(2.5))
                                    .rounded_full()
                                    .bg(color),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(12.0))
                                    .text_color(tokens.text_muted)
                                    .child(kind.label()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(format_compact_tokens(val)),
                    )
            }))
            .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(12.0))
                            .text_color(tokens.text_muted)
                            .child("Total"),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child(format_compact_tokens(visible_total)),
                    ),
            )
            .when(day.total_cost > 0.0, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(tokens.ui_sans.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_faint)
                                .child("Spend"),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(format_usd(day.total_cost)),
                        ),
                )
            })
            .into_any_element()
    }

    // ── Card 2: Volt-style 100% Stacked Bar Chart (Share of spend by model) ───

    fn render_spend_bar_card(
        &self,
        report: &OmpUsageReport,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let mode = if report.spend_uses_cost {
            self.spend_bar_mode
        } else {
            SpendBarMode::SharePct
        };
        let n_days = report.days.len();
        let hovered_ix = self.bar_hovered_day.filter(|&i| i < n_days);

        let y_cost_ceil = nice_cost_axis_ceiling(report.max_daily_cost);

        let legend = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.0))
            .children(report.spend_series.iter().map(|entry| {
                let color = Self::model_series_color(entry.color_slot, is_dark);
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.5))
                    .child(
                        div()
                            .w(px(10.0))
                            .h(px(10.0))
                            .rounded(px(2.5))
                            .bg(color),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(12.0))
                            .text_color(tokens.text_muted)
                            .child(entry.label.clone()),
                    )
            }));

        let mode_toggle = report.spend_uses_cost.then(|| {
            let seg_bg = if is_dark {
                Hsla::white().opacity(0.05)
            } else {
                Hsla::black().opacity(0.045)
            };
            div()
                .p(px(2.0))
                .rounded(px(7.0))
                .bg(seg_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .gap(px(2.0))
                .children(
                    [
                        (SpendBarMode::SharePct, "Share %"),
                        (SpendBarMode::AbsoluteUsd, "Spend $"),
                    ]
                    .into_iter()
                    .map(|(m, label)| {
                        let active = mode == m;
                        let btn = Button::new(SharedString::from(format!("spend-mode-{label}")))
                            .xsmall()
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.spend_bar_mode = m;
                                cx.notify();
                            }));
                        if active { btn.outline() } else { btn.ghost() }
                    }),
                )
        });

        // Precompute stacked bar segments per day: Vec<Vec<(color, frac_bottom, frac_top)>>
        let series_colors: Vec<Hsla> = report
            .spend_series
            .iter()
            .map(|s| Self::model_series_color(s.color_slot, is_dark))
            .collect();

        let spend_uses_cost = report.spend_uses_cost;
        let bars_per_day: Vec<Vec<(Hsla, f32, f32)>> = report
            .days
            .iter()
            .map(|day| {
                let mut segs = Vec::new();
                let denom = match mode {
                    SpendBarMode::SharePct => {
                        if spend_uses_cost {
                            day.total_cost
                        } else {
                            day.total_tokens as f64
                        }
                    }
                    SpendBarMode::AbsoluteUsd => y_cost_ceil.max(1e-6),
                };
                if denom <= 0.0 {
                    return segs;
                }
                let mut acc = 0.0_f32;
                for (s_ix, &color) in series_colors.iter().enumerate() {
                    let raw = if spend_uses_cost {
                        day.model_spend.get(s_ix).copied().unwrap_or(0.0)
                    } else {
                        day.model_tokens.get(s_ix).copied().unwrap_or(0) as f64
                    };
                    if raw <= 0.0 {
                        continue;
                    }
                    let frac = (raw / denom) as f32;
                    let next = (acc + frac).min(1.0);
                    if next > acc {
                        segs.push((color, acc, next));
                        acc = next;
                    }
                }
                segs
            })
            .collect();

        let bounds_writer = Rc::clone(&self.bar_bounds);
        let bounds_for_move = Rc::clone(&self.bar_bounds);
        let grid_color = if is_dark {
            Hsla::white().opacity(0.12)
        } else {
            Hsla::black().opacity(0.11)
        };
        let hover_col_bg = if is_dark {
            Hsla::white().opacity(0.05)
        } else {
            Hsla::black().opacity(0.045)
        };
        let chart_h = 216.0_f32;

        let bar_canvas = canvas(
            move |bounds, _window, _cx| {
                bounds_writer.set(bounds);
            },
            move |bounds: Bounds<Pixels>, (), window, _cx| {
                let bx: f32 = bounds.origin.x.into();
                let by: f32 = bounds.origin.y.into();
                let bw: f32 = bounds.size.width.into();
                let bh: f32 = bounds.size.height.into();
                let plot_l = bx + CHART_LEFT_GUTTER;
                let plot_r = (bx + bw - CHART_RIGHT_PAD).max(plot_l + 20.0);
                let plot_t = by + CHART_TOP_PAD;
                let plot_b = (by + bh - CHART_BOTTOM_GUTTER).max(plot_t + 20.0);
                let plot_w = plot_r - plot_l;
                let plot_h = plot_b - plot_t;

                // Dotted horizontal grid lines at 0%, 25%, 50%, 75%, 100%.
                for step in 0..=4 {
                    let frac = step as f32 / 4.0;
                    let gy = plot_b - frac * plot_h;
                    paint_dotted_hline(window, plot_l, plot_r, gy, grid_color);
                }

                if n_days == 0 {
                    return;
                }

                let slot_w = plot_w / n_days as f32;
                let bar_w = (slot_w * 0.66).clamp(3.0, 34.0);

                for (ix, segs) in bars_per_day.iter().enumerate() {
                    let cx_bar = plot_l + (ix as f32 + 0.5) * slot_w;
                    let is_hov = hovered_ix == Some(ix);

                    if is_hov {
                        let col_w = (bar_w + 8.0).min(slot_w.max(bar_w));
                        window.paint_quad(quad(
                            Bounds::new(
                                point(px(cx_bar - col_w * 0.5), px(plot_t)),
                                size(px(col_w), px(plot_h)),
                            ),
                            Corners::all(px(5.0)),
                            hover_col_bg,
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }

                    let seg_count = segs.len();
                    for (seg_i, &(color, b_frac, t_frac)) in segs.iter().enumerate() {
                        let y_top = plot_b - t_frac * plot_h;
                        let y_bot = plot_b - b_frac * plot_h;
                        let h = (y_bot - y_top).max(1.5);
                        let is_topmost = seg_i + 1 == seg_count;
                        let corners = if is_topmost {
                            Corners {
                                top_left: px(2.5),
                                top_right: px(2.5),
                                bottom_left: px(0.0),
                                bottom_right: px(0.0),
                            }
                        } else {
                            Corners::default()
                        };
                        let alpha = if hovered_ix.is_some() && !is_hov {
                            0.62
                        } else {
                            0.96
                        };
                        window.paint_quad(quad(
                            Bounds::new(
                                point(px(cx_bar - bar_w * 0.5), px(y_top)),
                                size(px(bar_w), px(h)),
                            ),
                            corners,
                            color.opacity(alpha),
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }
                }
            },
        )
        .size_full();

        let plot_inner_h = chart_h - CHART_TOP_PAD - CHART_BOTTOM_GUTTER;
        let y_labels = (0..=4).map(|i| {
            let frac = 1.0 - (i as f32 / 4.0);
            let y_pos = CHART_TOP_PAD + (i as f32 / 4.0) * plot_inner_h - 7.0;
            let text = match mode {
                SpendBarMode::SharePct => format!("{}%", (frac * 100.0).round() as u32),
                SpendBarMode::AbsoluteUsd => format_usd(y_cost_ceil * frac as f64),
            };
            div()
                .absolute()
                .left_0()
                .top(px(y_pos))
                .w(px(CHART_LEFT_GUTTER - 8.0))
                .flex()
                .justify_end()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(text)
        });

        let measured_w: f32 = f32::from(self.bar_bounds.get().size.width).max(320.0);
        let plot_w_est = (measured_w - CHART_LEFT_GUTTER - CHART_RIGHT_PAD).max(40.0);
        let slot_w_est = plot_w_est / n_days.max(1) as f32;

        let x_tick_indices = pick_x_tick_indices(n_days, 5);
        let x_axis_labels = x_tick_indices.into_iter().map(|ix| {
            let cx_bar = CHART_LEFT_GUTTER + (ix as f32 + 0.5) * slot_w_est;
            let clamped_left = (cx_bar - 24.0).clamp(CHART_LEFT_GUTTER - 4.0, measured_w - 58.0);
            div()
                .absolute()
                .left(px(clamped_left))
                .bottom(px(5.0))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(report.days[ix].short_label.clone())
        });

        let hover_date_pill = hovered_ix.map(|ix| {
            let cx_bar = CHART_LEFT_GUTTER + (ix as f32 + 0.5) * slot_w_est;
            let pill_w = 56.0_f32;
            let pill_left =
                (cx_bar - pill_w * 0.5).clamp(CHART_LEFT_GUTTER - 8.0, measured_w - pill_w - 4.0);
            let pill_bg = if is_dark {
                Hsla::white().opacity(0.94)
            } else {
                rgb_hex(0x181B22)
            };
            let pill_fg = if is_dark {
                rgb_hex(0x111318)
            } else {
                Hsla::white()
            };
            div()
                .absolute()
                .left(px(pill_left))
                .bottom(px(2.0))
                .w(px(pill_w))
                .py(px(2.5))
                .rounded_full()
                .bg(pill_bg)
                .flex()
                .items_center()
                .justify_center()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pill_fg)
                .child(report.days[ix].short_label.clone())
        });

        let hover_tooltip = hovered_ix.map(|ix| {
            let day = &report.days[ix];
            let cx_bar = CHART_LEFT_GUTTER + (ix as f32 + 0.5) * slot_w_est;
            let tip_w = 232.0_f32;
            let place_left = cx_bar > CHART_LEFT_GUTTER + plot_w_est * 0.55;
            let tip_left = if place_left {
                (cx_bar - tip_w - 16.0).max(CHART_LEFT_GUTTER + 4.0)
            } else {
                (cx_bar + 16.0).min((measured_w - tip_w - 6.0).max(CHART_LEFT_GUTTER))
            };
            Self::render_spend_tooltip(report, day, tip_left, tip_w, tokens)
        });

        div()
            .w_full()
            .p(px(20.0))
            .rounded(px(12.0))
            .bg(Self::card_surface(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(17.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(report.spend_headline.clone()),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(12.5))
                                    .text_color(tokens.text_muted)
                                    .child(report.spend_subtitle.clone()),
                            ),
                    )
                    .when_some(mode_toggle, |d, el| d.child(el)),
            )
            .child(legend)
            .child(
                div()
                    .id("usage-spend-bar-plot")
                    .relative()
                    .w_full()
                    .h(px(chart_h))
                    .mt(px(4.0))
                    .child(bar_canvas)
                    .children(y_labels)
                    .children(x_axis_labels)
                    .when_some(hover_date_pill, |d, el| d.child(el))
                    .when_some(hover_tooltip, |d, el| d.child(el))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let b = bounds_for_move.get();
                        let bw: f32 = b.size.width.into();
                        if bw <= 1.0 || n_days == 0 {
                            return;
                        }
                        let local_x = f32::from(ev.position.x) - f32::from(b.origin.x);
                        let plot_w = (bw - CHART_LEFT_GUTTER - CHART_RIGHT_PAD).max(1.0);
                        let ix = if local_x < CHART_LEFT_GUTTER || local_x > CHART_LEFT_GUTTER + plot_w
                        {
                            None
                        } else {
                            let rel = (local_x - CHART_LEFT_GUTTER) / plot_w;
                            Some(((rel * n_days as f32).floor() as usize).min(n_days - 1))
                        };
                        if this.bar_hovered_day != ix {
                            this.bar_hovered_day = ix;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.bar_hovered_day.is_some() {
                            this.bar_hovered_day = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_spend_tooltip(
        report: &OmpUsageReport,
        day: &DailyUsageBucket,
        left_px: f32,
        width_px: f32,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let tip_bg = if is_dark {
            mix_hsla(tokens.surface_dialog, rgb_hex(0x0A0C10), 0.35)
        } else {
            tokens.surface_dialog
        };

        let mut rows: Vec<(String, Hsla, String, String)> = Vec::new();
        for (ix, series) in report.spend_series.iter().enumerate() {
            let color = Self::model_series_color(series.color_slot, is_dark);
            if report.spend_uses_cost {
                let cost = day.model_spend.get(ix).copied().unwrap_or(0.0);
                if cost <= 0.0 {
                    continue;
                }
                let pct = if day.total_cost > 0.0 {
                    (cost / day.total_cost) * 100.0
                } else {
                    0.0
                };
                rows.push((
                    series.label.clone(),
                    color,
                    format_usd(cost),
                    format!("{pct:.0}%"),
                ));
            } else {
                let toks = day.model_tokens.get(ix).copied().unwrap_or(0);
                if toks == 0 {
                    continue;
                }
                let pct = if day.total_tokens > 0 {
                    (toks as f64 / day.total_tokens as f64) * 100.0
                } else {
                    0.0
                };
                rows.push((
                    series.label.clone(),
                    color,
                    format_compact_tokens(toks),
                    format!("{pct:.0}%"),
                ));
            }
        }

        div()
            .absolute()
            .left(px(left_px))
            .top(px(16.0))
            .w(px(width_px))
            .px(px(13.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .bg(tip_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(popover_shadows(is_dark))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(tokens.ui_sans.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_muted)
                    .child(day.tooltip_label.clone()),
            )
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_faint)
                        .child("No usage on this day"),
                )
            })
            .children(rows.into_iter().map(|(label, color, val_str, pct_str)| {
                div()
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
                            .gap(px(7.0))
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded(px(2.0))
                                    .flex_none()
                                    .bg(color),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(tokens.text_muted)
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_none()
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(val_str),
                            )
                            .child(
                                div()
                                    .w(px(30.0))
                                    .flex()
                                    .justify_end()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .child(pct_str),
                            ),
                    )
            }))
            .when(day.requests > 0, |d| {
                d.child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(12.0))
                                    .text_color(tokens.text_muted)
                                    .child("Total"),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(if report.spend_uses_cost {
                                        format_usd(day.total_cost)
                                    } else {
                                        format_compact_tokens(day.total_tokens)
                                    }),
                            ),
                    )
            })
            .into_any_element()
    }

    // ── Card 3: Models & Projects Breakdown Table ─────────────────────────────

    fn render_breakdown_card(
        &self,
        report: &OmpUsageReport,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = tokens.is_dark;
        let seg_bg = if is_dark {
            Hsla::white().opacity(0.05)
        } else {
            Hsla::black().opacity(0.045)
        };
        let seg_active = if is_dark {
            Hsla::white().opacity(0.12)
        } else {
            Hsla::white().opacity(0.92)
        };

        let _ = seg_active;
        let tabs = div()
            .p(px(2.0))
            .rounded(px(7.0))
            .bg(seg_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(
                [
                    (BreakdownTab::Models, format!("Models ({})", report.models.len())),
                    (BreakdownTab::Projects, format!("Projects ({})", report.projects.len())),
                ]
                .into_iter()
                .map(|(tab, label)| {
                    let active = self.breakdown_tab == tab;
                    let btn = Button::new(SharedString::from(format!("usage-bd-tab-{tab:?}")))
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.breakdown_tab = tab;
                            cx.notify();
                        }));
                    if active { btn.outline() } else { btn.ghost() }
                }),
            );

        let body = match self.breakdown_tab {
            BreakdownTab::Models => self.render_models_table(&report.models, tokens),
            BreakdownTab::Projects => self.render_projects_table(&report.projects, tokens, cx),
        };

        div()
            .w_full()
            .p(px(20.0))
            .rounded(px(12.0))
            .bg(Self::card_surface(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .font_family(tokens.ui_sans.clone())
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child("Breakdown"),
                    )
                    .child(tabs),
            )
            .child(body)
            .into_any_element()
    }

    fn render_models_table(
        &self,
        models: &[ModelUsageSummary],
        tokens: &ThemeTokens,
    ) -> AnyElement {
        if models.is_empty() {
            return div()
                .py(px(16.0))
                .font_family(tokens.ui_sans.clone())
                .text_size(px(12.5))
                .text_color(tokens.text_faint)
                .child("No model usage in this time range.")
                .into_any_element();
        }
        let is_dark = tokens.is_dark;
        let header = div()
            .w_full()
            .pb(px(8.0))
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(10.0))
            .font_family(tokens.ui_sans.clone())
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(tokens.text_faint)
            .child(div().flex_1().min_w(px(180.0)).child("Model"))
            .child(div().w(px(64.0)).flex().justify_end().child("Requests"))
            .child(div().w(px(74.0)).flex().justify_end().child("Cache read"))
            .child(div().w(px(70.0)).flex().justify_end().child("Output"))
            .child(div().w(px(74.0)).flex().justify_end().child("Total"))
            .child(div().w(px(120.0)).flex().justify_end().child("Spend"));

        let rows = models.iter().map(|m| {
            let color = Self::model_series_color(m.color_slot, is_dark);
            let share = m.cost_share_pct.clamp(0.0, 100.0) as f32;
            let bar_track = if is_dark {
                Hsla::white().opacity(0.07)
            } else {
                Hsla::black().opacity(0.07)
            };
            div()
                .w_full()
                .py(px(9.0))
                .border_b_1()
                .border_color(tokens.border_subtle.opacity(0.65))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(9.0))
                                .h(px(9.0))
                                .rounded(px(2.5))
                                .flex_none()
                                .bg(color),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(m.model.clone()),
                        )
                        .when(!m.provider.is_empty() && m.provider != "unknown", |d| {
                            d.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(bar_track)
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .flex_none()
                                    .child(m.provider.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .w(px(64.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child(m.requests.to_string()),
                )
                .child(
                    div()
                        .w(px(74.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child(format_compact_tokens(m.cache_read_tokens)),
                )
                .child(
                    div()
                        .w(px(70.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child(format_compact_tokens(m.output_tokens)),
                )
                .child(
                    div()
                        .w(px(74.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text)
                        .child(format_compact_tokens(m.total_tokens)),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .child(format_usd(m.total_cost)),
                                )
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(format!("{:.0}%", m.cost_share_pct)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(84.0))
                                .h(px(3.0))
                                .rounded_full()
                                .bg(bar_track)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(px((84.0 * share / 100.0).max(if share > 0.0 {
                                            2.0
                                        } else {
                                            0.0
                                        })))
                                        .rounded_full()
                                        .bg(color),
                                ),
                        ),
                )
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    fn render_projects_table(
        &self,
        projects: &[ProjectUsageSummary],
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if projects.is_empty() {
            return div()
                .py(px(16.0))
                .font_family(tokens.ui_sans.clone())
                .text_size(px(12.5))
                .text_color(tokens.text_faint)
                .child("No project sessions in this time range.")
                .into_any_element();
        }
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let header = div()
            .w_full()
            .pb(px(8.0))
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(10.0))
            .font_family(tokens.ui_sans.clone())
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(tokens.text_faint)
            .child(div().flex_1().min_w(px(180.0)).child("Project (click to filter)"))
            .child(div().w(px(68.0)).flex().justify_end().child("Sessions"))
            .child(div().w(px(68.0)).flex().justify_end().child("Requests"))
            .child(div().w(px(80.0)).flex().justify_end().child("Tokens"))
            .child(div().w(px(96.0)).flex().justify_end().child("Spend"));

        let rows = projects.iter().map(|p| {
            let selected = self.project_filter.as_deref() == Some(p.project_key.as_str());
            let key = p.project_key.clone();
            div()
                .id(SharedString::from(format!("usage-proj-row-{}", p.project_key)))
                .w_full()
                .px(px(6.0))
                .py(px(8.5))
                .rounded(px(6.0))
                .when(selected, |d| d.bg(active_bg))
                .hover(move |s| s.bg(hover_bg))
                .border_b_1()
                .border_color(tokens.border_subtle.opacity(0.5))
                .flex()
                .items_center()
                .gap(px(10.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if this.project_filter.as_deref() == Some(key.as_str()) {
                        None
                    } else {
                        Some(key.clone())
                    };
                    this.set_project_filter(next, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Folder)
                                .size(px(13.0))
                                .text_color(if selected {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(tokens.ui_sans.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(p.label.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(p.project_key.clone()),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(px(68.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child(p.sessions.to_string()),
                )
                .child(
                    div()
                        .w(px(68.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child(p.requests.to_string()),
                )
                .child(
                    div()
                        .w(px(80.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .text_color(tokens.text)
                        .child(format_compact_tokens(p.total_tokens)),
                )
                .child(
                    div()
                        .w(px(96.0))
                        .flex()
                        .justify_end()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child(format_usd(p.total_cost)),
                )
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    fn render_empty_state(
        &self,
        tokens: &ThemeTokens,
        has_any_events: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dir_hint = self
            .dataset
            .as_ref()
            .map(|d| d.sessions_dir.display().to_string())
            .unwrap_or_else(|| "~/.omp/agent/sessions".to_string());

        let (title, body) = if has_any_events {
            (
                "No OMP usage in this filter",
                "Try expanding the time range to All or clearing the active project filter."
                    .to_string(),
            )
        } else {
            (
                "No OMP usage recorded yet",
                format!(
                    "Start an OMP Agent session and your token and spend insights will appear here from {dir_hint}."
                ),
            )
        };

        div()
            .w_full()
            .py(px(56.0))
            .px(px(24.0))
            .rounded(px(12.0))
            .bg(Self::card_surface(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                Icon::new(IconName::ChartArea)
                    .size(px(28.0))
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .font_family(tokens.ui_sans.clone())
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text)
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .font_family(tokens.ui_sans.clone())
                    .text_size(px(12.5))
                    .text_color(tokens.text_muted)
                    .child(body),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(has_any_events, |d| {
                        d.child(
                            Button::new("usage-reset-filters-btn")
                                .outline()
                                .small()
                                .label("Show all sessions")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.project_filter = None;
                                    this.range = OmpUsageRange::AllTime;
                                    this.user_picked_range = true;
                                    this.rebuild_report(cx);
                                })),
                        )
                    })
                    .when(!has_any_events, |d| {
                        d.child(
                            Button::new("usage-open-agent-btn")
                                .primary()
                                .small()
                                .icon(IconName::Sparkles)
                                .label("Open OMP Agent")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(UsageInsightsEvent::OpenOmpAgent);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for UsageInsightsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_theme = cx.global::<AppThemeState>();
        let tokens = app_theme.tokens.clone();
        let top_pad = if app_theme.settings.layout == LayoutMode::Float {
            58.0
        } else {
            24.0
        };
        let has_any_events = self
            .dataset
            .as_ref()
            .is_some_and(|d| !d.events.is_empty());

        let content: AnyElement = if self.loading && self.report.is_none() {
            div()
                .w_full()
                .py(px(72.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(Spinner::new().small().color(tokens.accent))
                .child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(12.5))
                        .text_color(tokens.text_muted)
                        .child("Loading OMP session usage…"),
                )
                .into_any_element()
        } else if let Some(report) = self.report.clone() {
            if report.totals.requests == 0 {
                self.render_empty_state(&tokens, has_any_events, cx)
            } else {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(self.render_kpi_strip(&report, &tokens))
                    .child(self.render_token_area_card(&report, &tokens, cx))
                    .child(self.render_spend_bar_card(&report, &tokens, cx))
                    .child(self.render_breakdown_card(&report, &tokens, cx))
                    .into_any_element()
            }
        } else {
            self.render_empty_state(&tokens, false, cx)
        };

        div()
            .id("usage-insights-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(tokens.pane_bg)
            .overflow_y_scrollbar()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if this.project_menu_open {
                        this.project_menu_open = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(1040.0))
                    .mx_auto()
                    .px(px(28.0))
                    .pt(px(top_pad))
                    .pb(px(40.0))
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(self.render_header(&tokens, cx))
                    .child(content),
            )
    }
}

// ── Chart Geometry & GPU Painting Helpers ─────────────────────────────────────

fn day_index_to_x(ix: usize, total: usize, plot_l: f32, plot_w: f32) -> f32 {
    if total <= 1 {
        plot_l + plot_w * 0.5
    } else {
        plot_l + (ix as f32 / (total - 1) as f32) * plot_w
    }
}

fn x_to_day_index(local_x: f32, total: usize, plot_l: f32, plot_w: f32) -> Option<usize> {
    if total == 0 || local_x < plot_l - 8.0 || local_x > plot_l + plot_w + 8.0 {
        return None;
    }
    if total == 1 {
        return Some(0);
    }
    let rel = ((local_x - plot_l) / plot_w).clamp(0.0, 1.0);
    Some((rel * (total - 1) as f32).round() as usize)
}

fn pick_x_tick_indices(total: usize, max_ticks: usize) -> Vec<usize> {
    if total == 0 {
        return Vec::new();
    }
    if total <= max_ticks {
        return (0..total).collect();
    }
    let count = max_ticks.max(2);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let ix = ((i as f32 / (count - 1) as f32) * (total - 1) as f32).round() as usize;
        if out.last().copied() != Some(ix) {
            out.push(ix);
        }
    }
    out
}

fn paint_dotted_hline(window: &mut Window, x0: f32, x1: f32, y: f32, color: Hsla) {
    let mut x = x0;
    let dot_w = 1.6_f32;
    let gap = 4.5_f32;
    while x < x1 {
        let w = dot_w.min(x1 - x);
        window.paint_quad(quad(
            Bounds::new(point(px(x), px(y)), size(px(w), px(1.0))),
            Corners::default(),
            color,
            Edges::default(),
            Hsla::transparent_black(),
            BorderStyle::Solid,
        ));
        x += dot_w + gap;
    }
}

/// Samples a Fritsch–Carlson monotone cubic spline through `pts`, clamped inside `[y_min, y_max]`
/// so flat zero spans stay crisp and peaks curve smoothly without undershooting zero.
fn sample_monotone_polyline(
    pts: &[(f32, f32)],
    substeps: usize,
    y_min: f32,
    y_max: f32,
) -> Vec<(f32, f32)> {
    let n = pts.len();
    if n <= 1 {
        return pts.to_vec();
    }
    if n == 2 {
        return pts.to_vec();
    }

    let mut dx = vec![0.0_f32; n - 1];
    let mut slopes = vec![0.0_f32; n - 1];
    for i in 0..(n - 1) {
        dx[i] = (pts[i + 1].0 - pts[i].0).max(1e-4);
        slopes[i] = (pts[i + 1].1 - pts[i].1) / dx[i];
    }

    let mut tangents = vec![0.0_f32; n];
    tangents[0] = slopes[0];
    tangents[n - 1] = slopes[n - 2];
    for i in 1..(n - 1) {
        if slopes[i - 1] * slopes[i] <= 0.0 {
            tangents[i] = 0.0;
        } else {
            let w1 = 2.0 * dx[i] + dx[i - 1];
            let w2 = dx[i] + 2.0 * dx[i - 1];
            tangents[i] = (w1 + w2) / (w1 / slopes[i - 1] + w2 / slopes[i]);
        }
    }

    // Fritsch–Carlson monotonicity constraint
    for i in 0..(n - 1) {
        if slopes[i].abs() < 1e-6 {
            tangents[i] = 0.0;
            tangents[i + 1] = 0.0;
        } else {
            let a = tangents[i] / slopes[i];
            let b = tangents[i + 1] / slopes[i];
            let sq = a * a + b * b;
            if sq > 9.0 {
                let t = 3.0 / sq.sqrt();
                tangents[i] = t * a * slopes[i];
                tangents[i + 1] = t * b * slopes[i];
            }
        }
    }

    let steps = substeps.max(2);
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    for i in 0..(n - 1) {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[i + 1];
        let h = x1 - x0;
        let m0 = tangents[i];
        let m1 = tangents[i + 1];
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let x = x0 + t * h;
            let y = (h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1).clamp(y_min, y_max);
            out.push((x, y));
        }
    }
    out.push(pts[n - 1]);
    out
}

/// Evaluates `y(x)` on a monotonically X-sorted polyline.
fn eval_polyline_y(poly: &[(f32, f32)], x: f32) -> f32 {
    if poly.is_empty() {
        return 0.0;
    }
    if x <= poly[0].0 {
        return poly[0].1;
    }
    let last = poly.len() - 1;
    if x >= poly[last].0 {
        return poly[last].1;
    }
    let idx = poly.partition_point(|p| p.0 < x).clamp(1, last);
    let (x0, y0) = poly[idx - 1];
    let (x1, y1) = poly[idx];
    let t = ((x - x0) / (x1 - x0).max(1e-4)).clamp(0.0, 1.0);
    y0 + t * (y1 - y0)
}

/// Paints crisp 45° bottom-left-to-top-right diagonal hatch segments strictly inside the band
/// bounded by `upper_poly` (smaller Y) and `lower_poly` (larger Y).
#[allow(clippy::too_many_arguments)]
fn paint_diagonal_hatch_between_curves(
    window: &mut Window,
    plot_l: f32,
    plot_r: f32,
    plot_t: f32,
    plot_b: f32,
    upper_poly: &[(f32, f32)],
    lower_poly: &[(f32, f32)],
    spacing: f32,
    color: Hsla,
) {
    let w = (plot_r - plot_l).max(1.0);
    let cols = (w / 2.0).ceil() as usize + 1;
    let dx = w / (cols - 1).max(1) as f32;

    let mut y_top_samples = Vec::with_capacity(cols);
    let mut y_bot_samples = Vec::with_capacity(cols);
    for i in 0..cols {
        let x = plot_l + i as f32 * dx;
        let yt = eval_polyline_y(upper_poly, x);
        let yb = eval_polyline_y(lower_poly, x);
        y_top_samples.push(yt);
        y_bot_samples.push(yb);
    }

    // Diagonal lines of form `y = c - x` (45° rising left-to-right).
    let c_start = plot_l + plot_t;
    let c_end = plot_r + plot_b;
    let mut c = c_start + spacing;
    while c < c_end {
        let x_min = plot_l.max(c - plot_b);
        let x_max = plot_r.min(c - plot_t);
        if x_max - x_min > 1.0 {
            let i_start = (((x_min - plot_l) / dx).floor() as usize).min(cols - 1);
            let i_end = (((x_max - plot_l) / dx).ceil() as usize).min(cols - 1);

            let mut seg_start: Option<(f32, f32)> = None;
            let mut prev_inside: Option<(f32, f32)> = None;

            for i in i_start..=i_end {
                let x = plot_l + i as f32 * dx;
                let y_line = c - x;
                let yt = y_top_samples[i];
                let yb = y_bot_samples[i];
                let inside = yb - yt > 1.5 && y_line >= yt && y_line <= yb;
                if inside {
                    if seg_start.is_none() {
                        seg_start = Some((x, y_line));
                    }
                    prev_inside = Some((x, y_line));
                } else if let (Some(p0), Some(p1)) = (seg_start.take(), prev_inside.take())
                    && (p1.0 - p0.0).abs() > 0.75
                {
                    let mut pb = PathBuilder::stroke(px(1.0));
                    pb.move_to(point(px(p0.0), px(p0.1)));
                    pb.line_to(point(px(p1.0), px(p1.1)));
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                }
            }
            if let (Some(p0), Some(p1)) = (seg_start, prev_inside)
                && (p1.0 - p0.0).abs() > 0.75
            {
                let mut pb = PathBuilder::stroke(px(1.0));
                pb.move_to(point(px(p0.0), px(p0.1)));
                pb.line_to(point(px(p1.0), px(p1.1)));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, color);
                }
            }
        }
        c += spacing;
    }
}
