use super::canvas_view::{chip_button, section_heading};
use super::{
    AutomationsPaneEvent, AutomationsPaneView, run_status_color, step_status_color,
    trigger_kind_color, trigger_kind_icon,
};
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use std::collections::HashMap;
use std::path::PathBuf;
use term_core::{
    CalendarEntry, CalendarEntryKind, CalendarViewMode, CivilDate, CivilDateTime, EventSource,
    RunMode, RunStatus, RunTriggerKind, WorkflowRun, automations_now_ms, build_calendar_entries,
    format_duration_compact, local_tz_offset_secs, truncate_one_line,
};

impl AutomationsPaneView {
    pub(super) fn render_calendar_workspace(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tz = local_tz_offset_secs();
        let now_ms = automations_now_ms();
        let today = CivilDateTime::from_unix_ms(now_ms, tz).date;

        let (range_start_date, range_end_date, period_title) = match self.cal_mode {
            CalendarViewMode::Day => (
                self.cal_anchor,
                self.cal_anchor.add_days(1),
                self.cal_anchor.format_long(),
            ),
            CalendarViewMode::Week => {
                let start = self.cal_anchor.week_start_monday();
                let end = start.add_days(6);
                let title = format!(
                    "{} {} – {} {}, {}",
                    start.month_short(),
                    start.day,
                    end.month_short(),
                    end.day,
                    end.year
                );
                (start, start.add_days(7), title)
            }
            CalendarViewMode::Month => {
                let grid = self.cal_anchor.month_grid_42();
                (
                    grid[0],
                    grid[41].add_days(1),
                    self.cal_anchor.format_month_year(),
                )
            }
        };

        let start_ms = range_start_date.start_of_day_ms(tz);
        let end_ms = range_end_date.start_of_day_ms(tz);
        let mut entries = build_calendar_entries(
            &self.snapshot.workflows,
            &self.snapshot.runs,
            start_ms,
            end_ms,
            now_ms,
            tz,
            self.cal_show_upcoming,
            self.cal_show_simulations,
        );
        if let Some(src_filter) = self.cal_source_filter {
            entries.retain(|e| e.trigger == src_filter);
        }

        let header = self.render_calendar_header(&period_title, today, cx);
        let body = match self.cal_mode {
            CalendarViewMode::Month => self.render_month_grid(&entries, today, cx),
            CalendarViewMode::Week => self.render_week_grid(&entries, today, now_ms, tz, cx),
            CalendarViewMode::Day => self.render_day_timeline(&entries, today, cx),
        };
        let detail = self.render_calendar_detail_panel(tz, cx);

        div()
            .size_full()
            .flex()
            .flex_row()
            .items_stretch()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(header)
                    .child(div().flex_1().min_h_0().w_full().child(body)),
            )
            .child(detail)
            .into_any_element()
    }

    fn render_calendar_header(
        &self,
        period_title: &str,
        today: CivilDate,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let mode_switcher = div()
            .p(px(2.0))
            .rounded(px(7.5))
            .bg(if tokens.is_dark {
                Hsla::white().opacity(0.05)
            } else {
                Hsla::black().opacity(0.045)
            })
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(CalendarViewMode::ALL.iter().copied().map(|m| {
                let active = self.cal_mode == m;
                let btn = Button::new(SharedString::from(format!("cal-mode-{m:?}")))
                    .label(m.label())
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cal_mode = m;
                        cx.notify();
                    }));
                if active { btn.outline() } else { btn.ghost() }
            }));

        let filter_sources: [(Option<RunTriggerKind>, &str); 6] = [
            (None, "All"),
            (Some(RunTriggerKind::Schedule), "Schedule"),
            (Some(RunTriggerKind::Event(EventSource::GitHub)), "GitHub"),
            (Some(RunTriggerKind::Event(EventSource::Slack)), "Slack"),
            (Some(RunTriggerKind::Event(EventSource::Linear)), "Linear"),
            (Some(RunTriggerKind::Event(EventSource::Sentry)), "Sentry"),
        ];

        div()
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .flex_none()
            .border_b_1()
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
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("cal-prev")
                                    .icon(IconName::ChevronLeft)
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cal_anchor = match this.cal_mode {
                                            CalendarViewMode::Day => this.cal_anchor.add_days(-1),
                                            CalendarViewMode::Week => this.cal_anchor.add_days(-7),
                                            CalendarViewMode::Month => {
                                                this.cal_anchor.add_months(-1)
                                            }
                                        };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("cal-today")
                                    .label("Today")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cal_anchor = today;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("cal-next")
                                    .icon(IconName::ChevronRight)
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cal_anchor = match this.cal_mode {
                                            CalendarViewMode::Day => this.cal_anchor.add_days(1),
                                            CalendarViewMode::Week => this.cal_anchor.add_days(7),
                                            CalendarViewMode::Month => {
                                                this.cal_anchor.add_months(1)
                                            }
                                        };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .ml(px(4.0))
                                    .font_family(tokens.ui_sans.clone())
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(period_title.to_string()),
                            ),
                    )
                    .child(mode_switcher),
            )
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
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(filter_sources.into_iter().map(|(kind_opt, lbl)| {
                                let active = self.cal_source_filter == kind_opt;
                                let col = kind_opt
                                    .map(|k| trigger_kind_color(k, &tokens, &kt))
                                    .unwrap_or(tokens.accent);
                                chip_button(
                                    SharedString::from(format!("cal-src-{lbl}")),
                                    lbl,
                                    active,
                                    col,
                                    &tokens,
                                    cx.listener(move |this, _, _, cx| {
                                        this.cal_source_filter = kind_opt;
                                        cx.notify();
                                    }),
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Switch::new("cal-show-upcoming")
                                            .checked(self.cal_show_upcoming)
                                            .xsmall()
                                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                                this.cal_show_upcoming = *v;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_muted)
                                            .child("Upcoming"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Switch::new("cal-show-sims")
                                            .checked(self.cal_show_simulations)
                                            .xsmall()
                                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                                this.cal_show_simulations = *v;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_muted)
                                            .child("Simulations"),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    // ── Month View (6×7 Mon–Sun grid) ────────────────────────────────────────

    fn render_month_grid(
        &self,
        entries: &[CalendarEntry],
        today: CivilDate,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let grid = self.cal_anchor.month_grid_42();
        let mut by_date: HashMap<CivilDate, Vec<&CalendarEntry>> = HashMap::new();
        for e in entries {
            by_date.entry(e.local_dt.date).or_default().push(e);
        }

        let weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let hover_bg = tokens.hover_bg;

        let weeks: Vec<AnyElement> = grid
            .chunks_exact(7)
            .enumerate()
            .map(|(w_ix, week)| {
                div()
                    .id(SharedString::from(format!("cal-m-wk-{w_ix}")))
                    .flex_1()
                    .min_h(px(96.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .children(week.iter().copied().enumerate().map(|(d_ix, date)| {
                        let in_month = date.month == self.cal_anchor.month;
                        let is_today = date == today;
                        let is_anchor = date == self.cal_anchor;
                        let day_entries = by_date.get(&date).map(Vec::as_slice).unwrap_or(&[]);
                        let visible_cap = 3usize;
                        let overflow = day_entries.len().saturating_sub(visible_cap);

                        div()
                            .id(SharedString::from(format!(
                                "cal-m-cell-{}-{}-{}",
                                date.year, date.month, date.day
                            )))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(d_ix < 6, |d| d.border_r_1().border_color(tokens.border_subtle))
                            .when(!in_month, |d| {
                                d.bg(if tokens.is_dark {
                                    Hsla::black().opacity(0.14)
                                } else {
                                    Hsla::black().opacity(0.025)
                                })
                            })
                            .when(is_anchor && in_month, |d| {
                                d.bg(tokens.accent.opacity(0.055))
                            })
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .overflow_hidden()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cal_anchor = date;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded_full()
                                            .when(is_today, |d| d.bg(tokens.accent))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.0))
                                            .font_weight(if is_today {
                                                FontWeight::BOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if is_today {
                                                Hsla::white()
                                            } else if in_month {
                                                tokens.text
                                            } else {
                                                tokens.text_faint.opacity(0.6)
                                            })
                                            .child(date.day.to_string()),
                                    )
                                    .when(!day_entries.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(tokens.text_faint)
                                                .child(day_entries.len().to_string()),
                                        )
                                    }),
                            )
                            .children(day_entries.iter().take(visible_cap).enumerate().map(
                                |(ei, entry)| {
                                    self.render_calendar_pill(
                                        entry,
                                        SharedString::from(format!(
                                            "m-p-{}-{}-{}-{}",
                                            date.year, date.month, date.day, ei
                                        )),
                                        &tokens,
                                        &kt,
                                        cx,
                                    )
                                },
                            ))
                            .when(overflow > 0, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "m-more-{}-{}-{}",
                                            date.year, date.month, date.day
                                        )))
                                        .px(px(5.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .hover(move |s| s.bg(hover_bg))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.accent)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cal_anchor = date;
                                            this.cal_mode = CalendarViewMode::Day;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(format!("+{overflow} more")),
                                )
                            })
                    }))
                    .into_any_element()
            })
            .collect();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(px(28.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_row()
                    .children(weekdays.into_iter().map(|wd| {
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .px(px(8.0))
                            .font_size_weekday(&tokens)
                            .child(wd)
                    })),
            )
            .child(
                div()
                    .id("cal-month-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .children(weeks),
            )
            .into_any_element()
    }

    // ── Week View (7-day × 24-hour time grid) ────────────────────────────────

    fn render_week_grid(
        &self,
        entries: &[CalendarEntry],
        today: CivilDate,
        now_ms: u64,
        tz: i32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let start = self.cal_anchor.week_start_monday();
        let days: Vec<CivilDate> = (0..7).map(|i| start.add_days(i)).collect();
        let now_dt = CivilDateTime::from_unix_ms(now_ms, tz);

        let mut by_slot: HashMap<(CivilDate, u8), Vec<&CalendarEntry>> = HashMap::new();
        let mut count_by_day: HashMap<CivilDate, usize> = HashMap::new();
        for e in entries {
            by_slot
                .entry((e.local_dt.date, e.local_dt.hour))
                .or_default()
                .push(e);
            *count_by_day.entry(e.local_dt.date).or_insert(0) += 1;
        }

        let header_row = div()
            .w_full()
            .h(px(40.0))
            .flex_none()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_row()
            .child(
                div()
                    .w(px(54.0))
                    .flex_none()
                    .border_r_1()
                    .border_color(tokens.border_subtle),
            )
            .children(days.iter().copied().enumerate().map(|(ix, d)| {
                let is_today = d == today;
                let day_cnt = count_by_day.get(&d).copied().unwrap_or(0);
                div()
                    .id(SharedString::from(format!("cal-w-hdr-{ix}")))
                    .flex_1()
                    .min_w_0()
                    .when(ix < 6, |el| el.border_r_1().border_color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cal_anchor = d;
                        this.cal_mode = CalendarViewMode::Day;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if is_today {
                                tokens.accent
                            } else {
                                tokens.text_muted
                            })
                            .child(d.weekday_short()),
                    )
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_full()
                            .when(is_today, |el| el.bg(tokens.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_today {
                                Hsla::white()
                            } else {
                                tokens.text
                            })
                            .child(d.day.to_string()),
                    )
                    .when(day_cnt > 0, |el| {
                        el.child(
                            div()
                                .px(px(4.5))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(tokens.accent.opacity(0.16))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.5))
                                .text_color(tokens.accent)
                                .child(day_cnt.to_string()),
                        )
                    })
            }));

        // Show daytime/evening 08:00..=23:00 plus any early-morning 00:00..=07:00 hours with runs.
        let visible_hours: Vec<u8> = (0u8..24u8)
            .filter(|&h| h >= 8 || days.iter().any(|d| by_slot.contains_key(&(*d, h))))
            .collect();

        let hour_rows: Vec<AnyElement> = visible_hours
            .into_iter()
            .map(|hour| {
                let is_now_hour = now_dt.hour == hour;
                div()
                    .id(SharedString::from(format!("cal-wk-hr-{hour}")))
                    .w_full()
                    .min_h(px(36.0))
                    .border_b_1()
                    .border_color(tokens.border_subtle.opacity(0.65))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .child(
                        div()
                            .w(px(54.0))
                            .flex_none()
                            .pr(px(8.0))
                            .pt(px(4.0))
                            .border_r_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .justify_end()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.0))
                            .text_color(if is_now_hour {
                                tokens.accent
                            } else {
                                tokens.text_faint
                            })
                            .child(format!("{hour:02}:00")),
                    )
                    .children(days.iter().copied().enumerate().map(|(d_ix, d)| {
                        let slot_entries =
                            by_slot.get(&(d, hour)).map(Vec::as_slice).unwrap_or(&[]);
                        let is_current_slot = d == today && is_now_hour;
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(d_ix < 6, |el| {
                                el.border_r_1().border_color(tokens.border_subtle.opacity(0.65))
                            })
                            .when(is_current_slot, |el| {
                                el.bg(tokens.accent.opacity(0.06))
                            })
                            .p(px(3.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .children(slot_entries.iter().enumerate().map(|(ei, entry)| {
                                self.render_calendar_pill(
                                    entry,
                                    SharedString::from(format!("w-p-{d_ix}-{hour}-{ei}")),
                                    &tokens,
                                    &kt,
                                    cx,
                                )
                            }))
                    }))
                    .into_any_element()
            })
            .collect();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header_row)
            .child(
                div()
                    .id("cal-week-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .children(hour_rows),
            )
            .into_any_element()
    }

    // ── Day View (Summary Strip + Detailed Chronological Timeline) ───────────

    fn render_day_timeline(
        &self,
        entries: &[CalendarEntry],
        today: CivilDate,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;

        let mut total_live = 0usize;
        let mut succeeded = 0usize;
        let mut failed = 0usize;
        let mut upcoming = 0usize;
        let mut sims = 0usize;
        for e in entries {
            match &e.kind {
                CalendarEntryKind::ActualRun { mode, status, .. } => {
                    if *mode == RunMode::Simulation {
                        sims += 1;
                    } else {
                        total_live += 1;
                        match status {
                            RunStatus::Succeeded | RunStatus::Warning => succeeded += 1,
                            RunStatus::Failed => failed += 1,
                            _ => {}
                        }
                    }
                }
                CalendarEntryKind::ScheduledUpcoming { .. } => upcoming += 1,
            }
        }

        let stat_card = |label: &'static str, value: usize, col: Hsla| {
            div()
                .flex_1()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_baseline()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(col)
                        .child(value.to_string()),
                )
        };

        let mut by_hour: HashMap<u8, Vec<&CalendarEntry>> = HashMap::new();
        for e in entries {
            by_hour.entry(e.local_dt.hour).or_default().push(e);
        }

        let active_hours: Vec<u8> = if by_hour.is_empty() {
            (8..=18).collect()
        } else {
            // Keep all hours with activity plus core working hours so evening/early runs show cleanly.
            let mut hrs: Vec<u8> = (0u8..24u8)
                .filter(|h| by_hour.contains_key(h) || (*h >= 8 && *h <= 18 && *h % 2 == 0))
                .collect();
            hrs.sort_unstable();
            hrs.dedup();
            hrs
        };

        let day_rows: Vec<AnyElement> = active_hours
            .into_iter()
            .map(|hour| {
                let items = by_hour.get(&hour).map(Vec::as_slice).unwrap_or(&[]);
                div()
                    .id(SharedString::from(format!("cal-day-hr-{hour}")))
                    .w_full()
                    .min_h(px(if items.is_empty() { 34.0 } else { 62.0 }))
                    .border_b_1()
                    .border_color(tokens.border_subtle.opacity(0.6))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(
                        div()
                            .w(px(62.0))
                            .flex_none()
                            .pr(px(10.0))
                            .pt(px(8.0))
                            .flex()
                            .justify_end()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child(format!("{hour:02}:00")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .border_l_1()
                            .border_color(tokens.border_subtle)
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(items.iter().enumerate().map(|(ix, entry)| {
                                let trig_c = trigger_kind_color(entry.trigger, &tokens, &kt);
                                let (badge_text, badge_c, run_id_opt, is_upcoming) =
                                    match &entry.kind {
                                        CalendarEntryKind::ActualRun {
                                            run_id,
                                            mode,
                                            status,
                                            duration_ms,
                                            passed_steps,
                                            step_count,
                                            ..
                                        } => (
                                            format!(
                                                "{} · {passed_steps}/{step_count} steps · {}",
                                                status.label(*mode),
                                                format_duration_compact(*duration_ms)
                                            ),
                                            run_status_color(*status, *mode, &tokens, &kt),
                                            Some(*run_id),
                                            false,
                                        ),
                                        CalendarEntryKind::ScheduledUpcoming { enabled, .. } => (
                                            if *enabled {
                                                "Scheduled".to_string()
                                            } else {
                                                "Scheduled (paused)".to_string()
                                            },
                                            tokens.accent,
                                            None,
                                            true,
                                        ),
                                    };
                                let wf_id = entry.workflow_id;
                                let ts = entry.timestamp_ms;
                                let selected = match run_id_opt {
                                    Some(rid) => self.cal_selected_run_id == Some(rid),
                                    None => self.cal_selected_upcoming == Some((wf_id, ts)),
                                };

                                div()
                                    .id(SharedString::from(format!("day-card-{hour}-{ix}")))
                                    .w_full()
                                    .px(px(11.0))
                                    .py(px(8.0))
                                    .rounded(px(8.0))
                                    .bg(if selected {
                                        badge_c.opacity(0.14)
                                    } else if is_upcoming {
                                        tokens.accent.opacity(0.05)
                                    } else {
                                        tokens.surface_dialog.opacity(0.75)
                                    })
                                    .border_1()
                                    .border_color(if selected {
                                        badge_c
                                    } else {
                                        tokens.border_subtle
                                    })
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(rid) = run_id_opt {
                                            this.cal_selected_run_id = Some(rid);
                                            this.cal_selected_upcoming = None;
                                        } else {
                                            this.cal_selected_run_id = None;
                                            this.cal_selected_upcoming = Some((wf_id, ts));
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(tokens.text_muted)
                                                    .child(entry.local_dt.format_hh_mm()),
                                            )
                                            .child(
                                                Icon::new(trigger_kind_icon(entry.trigger))
                                                    .size(px(13.0))
                                                    .text_color(trig_c),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text)
                                                            .truncate()
                                                            .child(entry.workflow_name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(tokens.text_faint)
                                                            .truncate()
                                                            .child(entry.detail.clone()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .bg(badge_c.opacity(0.15))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(badge_c)
                                            .child(badge_text),
                                    )
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let _ = today;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(stat_card("Live runs", total_live, tokens.text))
                    .child(stat_card("Succeeded", succeeded, kt.success))
                    .child(stat_card("Failed", failed, kt.danger))
                    .child(stat_card("Upcoming", upcoming, tokens.accent))
                    .child(stat_card("Simulations", sims, kt.info)),
            )
            .child(
                div()
                    .id("cal-day-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .children(day_rows),
            )
            .into_any_element()
    }

    fn render_calendar_pill(
        &self,
        entry: &CalendarEntry,
        id: SharedString,
        tokens: &ThemeTokens,
        kt: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wf_id = entry.workflow_id;
        let ts = entry.timestamp_ms;
        let (accent, run_id_opt, is_sim, is_upcoming, paused) = match &entry.kind {
            CalendarEntryKind::ActualRun {
                run_id,
                mode,
                status,
                ..
            } => (
                run_status_color(*status, *mode, tokens, kt),
                Some(*run_id),
                *mode == RunMode::Simulation,
                false,
                false,
            ),
            CalendarEntryKind::ScheduledUpcoming { enabled, .. } => (
                trigger_kind_color(entry.trigger, tokens, kt),
                None,
                false,
                true,
                !*enabled,
            ),
        };
        let selected = match run_id_opt {
            Some(rid) => self.cal_selected_run_id == Some(rid),
            None => self.cal_selected_upcoming == Some((wf_id, ts)),
        };

        div()
            .id(id)
            .w_full()
            .px(px(5.5))
            .py(px(2.5))
            .rounded(px(4.5))
            .bg(if selected {
                accent.opacity(0.28)
            } else if is_upcoming {
                accent.opacity(if paused { 0.06 } else { 0.11 })
            } else {
                accent.opacity(0.17)
            })
            .border_1()
            .border_color(if selected {
                accent
            } else if is_upcoming {
                accent.opacity(0.32)
            } else {
                gpui_kit::transparent_black()
            })
            .when(paused, |d| d.opacity(0.65))
            .flex()
            .items_center()
            .gap(px(4.0))
            .overflow_hidden()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(rid) = run_id_opt {
                    this.cal_selected_run_id = Some(rid);
                    this.cal_selected_upcoming = None;
                } else {
                    this.cal_selected_run_id = None;
                    this.cal_selected_upcoming = Some((wf_id, ts));
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(9.5))
                    .text_color(accent)
                    .flex_none()
                    .child(entry.local_dt.format_hh_mm()),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .truncate()
                    .flex_1()
                    .child(entry.workflow_name.clone()),
            )
            .when(is_sim, |d| {
                d.child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(8.5))
                        .text_color(kt.info)
                        .child("SIM"),
                )
            })
            .into_any_element()
    }

    // ── Right Calendar Detail Inspector ──────────────────────────────────────

    fn render_calendar_detail_panel(&self, tz: i32, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();

        let content: AnyElement = if let Some(rid) = self.cal_selected_run_id
            && let Some(run) = self.snapshot.runs.iter().find(|r| r.id == rid).cloned()
        {
            self.render_calendar_run_detail(&run, tz, cx)
        } else if let Some((wf_id, ts)) = self.cal_selected_upcoming
            && let Some(wf) = self.snapshot.workflows.iter().find(|w| w.id == wf_id).cloned()
        {
            let dt = CivilDateTime::from_unix_ms(ts, tz);
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(section_heading("UPCOMING SCHEDULED RUN", &tokens))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .child(wf.name.clone()),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.5))
                        .text_color(tokens.accent)
                        .child(format!("{} · {}", dt.date.format_long(), dt.format_hh_mm())),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(if wf.enabled {
                            "Enabled — TermEmu will launch this workflow automatically when due."
                        } else {
                            "Paused — enable this workflow to let the scheduler fire it automatically."
                        }),
                )
                .child(section_heading("PIPELINE STEPS", &tokens))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(wf.nodes.iter().map(|n| {
                            div()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(tokens.text)
                                        .child(n.label.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(n.kind.type_label()),
                                )
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            Button::new("cal-up-open-canvas")
                                .label("Open canvas")
                                .icon(IconName::Workflow)
                                .small()
                                .outline()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_on_canvas(wf_id, None, window, cx);
                                })),
                        )
                        .child(
                            Button::new("cal-up-sim-now")
                                .label("Simulate now")
                                .icon(IconName::FlaskConical)
                                .small()
                                .outline()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_on_canvas(wf_id, None, window, cx);
                                    this.start_simulation(cx);
                                })),
                        )
                        .child(
                            Button::new("cal-up-run-now")
                                .label("Run now")
                                .icon(IconName::Play)
                                .small()
                                .primary()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_on_canvas(wf_id, None, window, cx);
                                    this.start_live_run(cx);
                                })),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_heading("RUN INSPECTOR", &tokens))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(tokens.text_muted)
                        .child("Select any completed run, active simulation, or upcoming scheduled slot on the calendar to inspect its steps and outputs."),
                )
                .when(!self.snapshot.runs.is_empty(), |d| {
                    let latest = &self.snapshot.runs[0];
                    let rid = latest.id;
                    let c = run_status_color(latest.status, latest.mode, &tokens, &kt);
                    d.child(section_heading("LATEST RUN", &tokens)).child(
                        div()
                            .id("cal-latest-shortcut")
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cal_selected_run_id = Some(rid);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(latest.workflow_name.clone()),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(c)
                                    .child(latest.status.label(latest.mode)),
                            ),
                    )
                })
                .into_any_element()
        };

        div()
            .w(px(316.0))
            .h_full()
            .flex_none()
            .bg(if tokens.is_dark {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.35)
            } else {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.45)
            })
            .border_l_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .id("cal-detail-scroll")
                    .size_full()
                    .overflow_y_scrollbar()
                    .p(px(14.0))
                    .child(content),
            )
            .into_any_element()
    }

    fn render_calendar_run_detail(
        &self,
        run: &WorkflowRun,
        tz: i32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let sc = run_status_color(run.status, run.mode, &tokens, &kt);
        let dt = CivilDateTime::from_unix_ms(run.started_at_ms, tz);
        let wf_id = run.workflow_id;
        let run_id = run.id;
        let cwd_open = PathBuf::from(&run.cwd);

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .px(px(6.5))
                            .py(px(2.0))
                            .rounded(px(4.5))
                            .bg(sc.opacity(0.16))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(sc)
                            .child(run.status.label(run.mode)),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child(format_duration_compact(run.duration_ms())),
                    ),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text)
                    .child(run.workflow_name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(tokens.text_muted)
                    .child(format!(
                        "{} at {} · {}",
                        dt.date.format_long(),
                        dt.format_hh_mm_ss(),
                        run.trigger_detail
                    )),
            )
            .when(run.total_cost_usd > 0.0, |d| {
                d.child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.accent)
                        .child(format!("OMP spend: ${:.4}", run.total_cost_usd)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(
                        Button::new("cal-det-canvas")
                            .label("Inspect on canvas")
                            .icon(IconName::Workflow)
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_workflow_on_canvas(wf_id, Some(run_id), window, cx);
                            })),
                    )
                    .when(run.mode == RunMode::Simulation, |d| {
                        d.child(
                            Button::new("cal-det-promote")
                                .label("Run live")
                                .icon(IconName::Play)
                                .xsmall()
                                .primary()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_on_canvas(wf_id, None, window, cx);
                                    this.start_live_run(cx);
                                })),
                        )
                    }),
            )
            .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
            .child(section_heading("STEP TRACE", &tokens))
            .children(run.steps.iter().map(|st| {
                let st_c = step_status_color(st.status, &tokens, &kt);
                let sid_opt = st.omp_session_id.clone();
                let cwd_c = cwd_open.clone();
                div()
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(st.node_label.clone()),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(st_c)
                                    .child(st.status.label(run.mode)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(truncate_one_line(&st.summary, 84)),
                    )
                    .when_some(sid_opt, |d, sid| {
                        d.child(
                            Button::new(SharedString::from(format!("cal-omp-{}", st.node_id)))
                                .label("Open OMP session")
                                .icon(IconName::ExternalLink)
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(AutomationsPaneEvent::OpenOmpSession {
                                        session_id: sid.clone(),
                                        cwd: cwd_c.clone(),
                                    });
                                })),
                        )
                    })
            }))
            .into_any_element()
    }
}

trait WeekdayHeaderExt: Styled {
    fn font_size_weekday(self, tokens: &ThemeTokens) -> Self {
        self.font_family(tokens.ui_sans.clone())
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tokens.text_faint)
    }
}

impl WeekdayHeaderExt for gpui_kit::Div {}
